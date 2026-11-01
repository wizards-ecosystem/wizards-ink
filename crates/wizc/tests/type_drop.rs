use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

use wizc::check::types::{EnumId, StructId, Ty};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};

thread_local! {
    #[cfg_attr(all(windows, target_env = "gnu"), expect(clippy::missing_const_for_thread_local, reason = "the initializer is already const; GNU Windows TLS expansion triggers this lint"))]
    static COUNTS: Cell<Option<Counts>> = const { Cell::new(None) };
}

#[global_allocator]
static ALLOCATOR: Allocator = Allocator;

#[derive(Clone, Copy, Default, Debug)]
struct Counts {
    allocations: usize,
    reallocations: usize,
    deallocations: usize,
}

struct Allocator;

// SAFETY: accounting cannot unwind; every call preserves `System`'s contract.
unsafe impl GlobalAlloc for Allocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        count(|counts| counts.allocations = counts.allocations.saturating_add(1));
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        count(|counts| counts.allocations = counts.allocations.saturating_add(1));
        // SAFETY: `GlobalAlloc` gives this method a valid layout.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        count(|counts| counts.deallocations = counts.deallocations.saturating_add(1));
        // SAFETY: the caller preserves `System`'s allocation and layout.
        unsafe { System.dealloc(pointer, layout) }
    }

    unsafe fn realloc(&self, pointer: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        count(|counts| counts.reallocations = counts.reallocations.saturating_add(1));
        // SAFETY: the caller supplies `System`'s block, layout, and new size.
        unsafe { System.realloc(pointer, layout, size) }
    }
}

struct Recording;

impl Drop for Recording {
    fn drop(&mut self) {
        COUNTS.with(|counts| counts.set(None));
    }
}

fn count(update: impl FnOnce(&mut Counts)) {
    let _ = COUNTS.try_with(|counts| {
        if let Some(mut value) = counts.get() {
            update(&mut value);
            counts.set(Some(value));
        }
    });
}

fn measure<T>(run: impl FnOnce() -> T) -> (T, Counts) {
    COUNTS.with(|counts| {
        assert!(counts.get().is_none());
        counts.set(Some(Counts::default()));
    });
    let recording = Recording;
    let value = run();
    let counts = COUNTS.with(|counts| counts.get().unwrap());
    drop(recording);
    (value, counts)
}

fn branches() -> Ty {
    Ty::Tuple(vec![
        Ty::Int,
        Ty::Float,
        Ty::Bool,
        Ty::Str,
        Ty::Never,
        Ty::Error,
        Ty::Param(2),
        Ty::Var(3),
        Ty::List(Box::new(Ty::Bool)),
        Ty::Set(Box::new(Ty::Int)),
        Ty::Deque(Box::new(Ty::Str)),
        Ty::Heap(Box::new(Ty::Float)),
        Ty::Task(Box::new(Ty::Never)),
        Ty::Chan(Box::new(Ty::Bool)),
        Ty::Map(
            Box::new(Ty::Tuple(vec![Ty::Int, Ty::Str])),
            Box::new(Ty::List(Box::new(Ty::Bool))),
        ),
        Ty::Fn(
            vec![Ty::Error, Ty::List(Box::new(Ty::Int)), Ty::Bool],
            Box::new(Ty::Tuple(vec![Ty::Str, Ty::Float])),
            wizc::check::types::Row::free(),
        ),
        Ty::Struct(StructId(0), vec![Ty::Bool, Ty::Param(0)]),
        Ty::Enum(EnumId(0), vec![Ty::Var(0), Ty::Error]),
    ])
}

fn empty_frames() -> Ty {
    let mut spare = Vec::with_capacity(8);
    spare.push(Ty::Error);
    Ty::Tuple(vec![
        Ty::Tuple(spare),
        Ty::Tuple(Vec::new()),
        Ty::List(Box::new(Ty::Error)),
        Ty::Map(Box::new(Ty::Error), Box::new(Ty::Error)),
        Ty::Map(Box::new(Ty::Error), Box::new(Ty::Int)),
        Ty::Map(Box::new(Ty::Int), Box::new(Ty::Error)),
        Ty::Fn(
            Vec::new(),
            Box::new(Ty::Error),
            wizc::check::types::Row::free(),
        ),
        Ty::Fn(
            Vec::new(),
            Box::new(Ty::Int),
            wizc::check::types::Row::free(),
        ),
        Ty::Fn(
            vec![Ty::Bool],
            Box::new(Ty::Error),
            wizc::check::types::Row::free(),
        ),
        Ty::Struct(StructId(0), Vec::new()),
        Ty::Enum(EnumId(0), Vec::new()),
    ])
}

fn nested() -> Ty {
    let mut value = Ty::Int;
    for level in 0..24 {
        value = match level % 4 {
            0 => Ty::List(Box::new(value)),
            1 => Ty::Tuple(vec![Ty::Bool, value, Ty::Str]),
            2 => Ty::Map(Box::new(value), Box::new(Ty::Bool)),
            _ => Ty::Fn(
                vec![Ty::Float, value],
                Box::new(Ty::unit()),
                wizc::check::types::Row::free(),
            ),
        };
    }
    value
}

fn verify_drop(build: fn() -> Ty) {
    let (value, built) = measure(build);
    assert_eq!(built.reallocations, 0);
    let ((), dropped) = measure(|| drop(std::hint::black_box(value)));
    assert_eq!(dropped.allocations, 0);
    assert_eq!(dropped.reallocations, 0);
    assert_eq!(
        dropped.deallocations,
        built.allocations - built.deallocations
    );
}

#[test]
fn type_destruction_releases_every_owner_without_allocating() {
    for build in [branches as fn() -> Ty, empty_frames, nested, || Ty::Error] {
        verify_drop(build);
    }
}

#[test]
fn stopped_compiler_cleanup_needs_no_further_allocation() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let (value, built) = measure(nested);
    assert!(request.cancel_handle().cancel());
    let ((), dropped) = measure(|| drop(std::hint::black_box(value)));
    assert_eq!(dropped.allocations, 0);
    assert_eq!(dropped.reallocations, 0);
    assert_eq!(
        dropped.deallocations,
        built.allocations - built.deallocations
    );
    assert_eq!(
        request.poll(),
        Err(wizc::compiler_control::CompilerError::Cancelled)
    );
}
