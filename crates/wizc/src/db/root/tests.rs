use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use super::*;
use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerUsage};
use crate::db::accounting::{
    AnalysisPurpose, AnalysisRole, ArenaCounts, RELEASE_ON_LEASING_THREAD,
};
use crate::db::arena::tests::{Fault, ProbeBudget};

fn control(work: u64, storage: u64) -> CompilerControl {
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

fn generous() -> CompilerControl {
    control(1_000_000, 1_000_000)
}

fn text(value: &str) -> Arc<str> {
    Arc::from(value)
}

/// Retains one program over one module and its implicit prelude, both over
/// one source over two texts, plus a role, and returns the program handle.
fn chain(
    store: &ArenaStore,
    budget: &dyn Budget,
    root: RootHandle,
) -> Result<Owned, CompilerError> {
    let source = store.retain_source(budget, root, &text("main.wzi"), &text("fn main() {}"))?;
    let module = store.retain_module(
        budget,
        root,
        &text("main"),
        &text("./main.wzi"),
        source,
        false,
    )?;
    let prelude = store.retain_module(
        budget,
        root,
        &text("prelude"),
        &text("prelude"),
        source,
        true,
    )?;
    let program = store.retain_program(budget, root, &[module], 0, Some(prelude))?;
    store.retain_role(
        budget,
        root,
        &AnalysisRole {
            root: text("main.wzi"),
            purpose: AnalysisPurpose::Speculation {
                selection: text("hover"),
            },
        },
    )?;
    Ok(Owned::Program(program))
}

/// Each arena reserves its record slots and its free list's alike: eight for
/// the six texts, four for every other arena.
const ARENA_SLOTS: u64 = 2 * (8 + 4 + 4 + 4 + 4 + 4);
/// Six text buckets of four slots in a map of eight, and one program bucket of
/// four in a map of four.
const BUCKET_SLOTS: u64 = (8 + 6 * 4) + (4 + 4);
/// The source, module and role indexes, four slots each.
const INDEX_SLOTS: u64 = 3 * 4;
/// The root's five members.
const MEMBER_SLOTS: u64 = 8;

const CHAIN: ArenaCounts = ArenaCounts {
    texts: 6,
    sources: 1,
    modules: 2,
    programs: 1,
    roles: 1,
    roots: 1,
    cache_cells: 0,
    buckets: 6 + 1,
    free_slots: 0,
    logical_capacity: ARENA_SLOTS + BUCKET_SLOTS + INDEX_SLOTS + MEMBER_SLOTS,
};

/// Every slot back on its free list; the buckets and the root's member set go
/// with their last entries, while the arenas, maps and indexes keep their slots.
const RELEASED: ArenaCounts = ArenaCounts {
    texts: 0,
    sources: 0,
    modules: 0,
    programs: 0,
    roles: 0,
    roots: 0,
    cache_cells: 0,
    buckets: 0,
    free_slots: 6 + 1 + 2 + 1 + 1 + 1,
    logical_capacity: ARENA_SLOTS + (8 + 4) + INDEX_SLOTS,
};

#[test]
fn dropping_a_root_releases_the_whole_chain_into_the_free_lists() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    chain(&store, &budget, root.root()).unwrap();
    assert_eq!(store.counts(), CHAIN);
    let before = budget.usage();
    drop(root);
    assert_eq!(budget.usage(), before);
    assert_eq!(store.counts(), RELEASED);
}

#[test]
fn rebuilding_after_release_reuses_every_slot_and_grows_nothing() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let mut first = None;
    for cycle in 0..5 {
        let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
        chain(&store, &budget, root.root()).unwrap();
        let counts = store.counts();
        drop(root);
        let after = store.counts();
        match first {
            None => first = Some((counts, after)),
            Some(expected) => assert_eq!((counts, after), expected, "cycle {cycle}"),
        }
        assert_eq!(after, RELEASED);
    }
}

#[test]
fn equal_texts_within_one_record_intern_once() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    let source = store
        .retain_source(&budget, root.root(), &text("same"), &text("same"))
        .unwrap();
    assert_eq!(store.counts().texts, 1);
    let module = store
        .retain_module(
            &budget,
            root.root(),
            &text("prelude"),
            &text("prelude"),
            source,
            true,
        )
        .unwrap();
    assert_eq!(store.counts().texts, 2);
    let again = store
        .retain_module(
            &budget,
            root.root(),
            &text("prelude"),
            &text("prelude"),
            source,
            true,
        )
        .unwrap();
    assert_eq!(again, module);
    let role = AnalysisRole {
        root: text("hover"),
        purpose: AnalysisPurpose::Speculation {
            selection: text("hover"),
        },
    };
    let handle = store.retain_role(&budget, root.root(), &role).unwrap();
    assert_eq!(store.counts().texts, 3);
    assert_eq!(
        store.retain_role(&budget, root.root(), &role).unwrap(),
        handle
    );
    assert_eq!((store.counts().modules, store.counts().roles), (1, 1));
}

#[test]
fn a_shared_record_survives_until_its_last_root_releases() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let first = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    let second = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    let a = store
        .retain_source(&budget, first.root(), &text("a.wzi"), &text(""))
        .unwrap();
    let b = store
        .retain_source(&budget, second.root(), &text("a.wzi"), &text(""))
        .unwrap();
    assert_eq!(a, b);
    let again = store
        .retain_source(&budget, first.root(), &text("a.wzi"), &text(""))
        .unwrap();
    assert_eq!(again, a);
    assert_eq!((store.counts().sources, store.counts().texts), (1, 2));
    drop(first);
    assert_eq!((store.counts().sources, store.counts().roots), (1, 1));
    drop(second);
    assert_eq!((store.counts().sources, store.counts().roots), (0, 0));
}

#[test]
fn a_panic_inside_a_scoped_root_returns_every_slot() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let result = catch_unwind(AssertUnwindSafe(|| {
        let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
        chain(&store, &budget, root.root()).unwrap();
        assert_eq!(store.counts(), CHAIN);
        panic!("work inside the scope failed");
    }));
    assert!(result.is_err());
    assert_eq!(store.counts(), RELEASED);
    let root = ScopedRoot::new(Arc::clone(&store), &generous()).unwrap();
    chain(&store, &generous(), root.root()).unwrap();
    assert_eq!(store.counts(), CHAIN);
}

#[test]
fn a_released_root_refuses_further_adoption_without_leaving_a_record() {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    let handle = root.root();
    drop(root);
    let stopped = generous();
    assert_eq!(
        store
            .retain_source(&stopped, handle, &text("a.wzi"), &text(""))
            .err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(stopped.stop_reason(), Some(CompilerError::Invalidated));
    let counts = store.counts();
    assert_eq!((counts.sources, counts.texts, counts.roots), (0, 0, 0));
    assert_eq!(counts.free_slots, 1 + 2 + 1);
}

fn chain_usage() -> CompilerUsage {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    chain(&store, &budget, root.root()).unwrap();
    budget.usage()
}

#[test]
fn retention_refuses_exact_one_under_without_a_live_record() {
    let usage = chain_usage();
    for (work, storage) in [
        (usage.work, usage.storage),
        (usage.work - 1, usage.storage),
        (usage.work, usage.storage - 1),
    ] {
        let store = Arc::new(ArenaStore::default());
        let budget = control(work, storage);
        let result = ScopedRoot::new(Arc::clone(&store), &budget)
            .and_then(|root| chain(&store, &budget, root.root()).map(|_| root));
        if (work, storage) == (usage.work, usage.storage) {
            let root = result.unwrap();
            assert_eq!(store.counts(), CHAIN);
            drop(root);
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(budget.stop_reason(), Some(error));
        }
        let counts = store.counts();
        assert_eq!(
            (
                counts.texts,
                counts.sources,
                counts.modules,
                counts.programs,
                counts.roles,
                counts.roots
            ),
            (0, 0, 0, 0, 0, 0)
        );
    }
}

fn chain_boundaries() -> (usize, usize) {
    let store = Arc::new(ArenaStore::default());
    let probe = ProbeBudget::new(generous(), Fault::None);
    let root = ScopedRoot::new(Arc::clone(&store), &probe).unwrap();
    chain(&store, &probe, root.root()).unwrap();
    (probe.charges.get(), probe.polls.get())
}

#[test]
fn cancellation_between_admission_and_the_arena_move_leaves_no_live_record() {
    let (charges, polls) = chain_boundaries();
    for fault in ProbeBudget::faults(charges, polls) {
        let store = Arc::new(ArenaStore::default());
        let probe = ProbeBudget::new(generous(), fault);
        let result = ScopedRoot::new(Arc::clone(&store), &probe)
            .and_then(|root| chain(&store, &probe, root.root()).map(|_| root));
        assert_eq!(result.err().unwrap(), CompilerError::Cancelled);
        let counts = store.counts();
        assert_eq!(
            (
                counts.texts,
                counts.sources,
                counts.modules,
                counts.programs,
                counts.roles,
                counts.roots
            ),
            (0, 0, 0, 0, 0, 0)
        );
    }
}

#[test]
fn a_panic_inside_a_store_operation_keeps_the_store_usable_and_releases_what_it_took() {
    let (charges, _) = chain_boundaries();
    for target in 1..=charges {
        let store = Arc::new(ArenaStore::default());
        let probe = ProbeBudget::new(generous(), Fault::PanicAfterCharge(target));
        let result = catch_unwind(AssertUnwindSafe(|| {
            let root = ScopedRoot::new(Arc::clone(&store), &probe).unwrap();
            let _ = chain(&store, &probe, root.root());
        }));
        assert!(result.is_err(), "charge {target}");
        let counts = store.counts();
        assert_eq!(
            (
                counts.texts,
                counts.sources,
                counts.modules,
                counts.programs,
                counts.roles,
                counts.roots
            ),
            (0, 0, 0, 0, 0, 0),
            "charge {target}"
        );
        let root = ScopedRoot::new(Arc::clone(&store), &generous()).unwrap();
        chain(&store, &generous(), root.root()).unwrap();
        assert_eq!(store.counts(), CHAIN, "charge {target}");
    }
}

/// Releases a root of the store it meters from inside that store's lease.
struct Releasing<'a> {
    control: &'a CompilerControl,
    store: &'a ArenaStore,
    root: Cell<Option<RootHandle>>,
}

impl Budget for Releasing<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        if let Some(root) = self.root.take() {
            self.store.release_root(root);
        }
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.stop_error(self.control.budget_error())
    }
}

#[test]
fn a_release_on_the_leasing_thread_fails_loudly() {
    let store = ArenaStore::default();
    let control = generous();
    let other = store.create_root(&control).unwrap();
    let releasing = Releasing {
        control: &control,
        store: &store,
        root: Cell::new(Some(other)),
    };
    let payload = catch_unwind(AssertUnwindSafe(|| store.create_root(&releasing)))
        .expect_err("the release panics instead of waiting");
    assert_eq!(
        payload.downcast_ref::<String>().map(String::as_str),
        Some(RELEASE_ON_LEASING_THREAD)
    );
    assert_eq!(store.counts().roots, 1);
    store.release_root(other);
    let root = store.create_root(&control).unwrap();
    assert_eq!(store.counts().roots, 1);
    store.release_root(root);
    assert_eq!(store.counts().roots, 0);
}

#[test]
fn retention_stops_with_the_store_mutex_unlocked() {
    let store = Arc::new(ArenaStore::default());
    let setup = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    let refused = control(0, 1_000_000);
    let observed = Arc::new(AtomicBool::new(false));
    let callback_observed = Arc::clone(&observed);
    let callback_store = Arc::clone(&store);
    let _registration = refused
        .register_signal(move || {
            callback_observed.store(callback_store.mutex_is_available(), Ordering::SeqCst);
        })
        .unwrap();
    assert!(matches!(
        store.retain_source(&refused, root.root(), &text("a.wzi"), &text("")),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(observed.load(Ordering::SeqCst));
    assert_eq!(store.counts().sources, 0);
}

/// Tries a second store operation, budgeted by `inner`, inside its own lease.
struct Reentrant<'a> {
    control: &'a CompilerControl,
    inner: CompilerControl,
    store: &'a ArenaStore,
    observed: RefCell<Option<Result<RootHandle, CompilerError>>>,
}

impl Budget for Reentrant<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        if self.observed.borrow().is_none() {
            *self.observed.borrow_mut() = Some(self.store.create_root(&self.inner));
        }
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.stop_error(self.control.budget_error())
    }
}

#[test]
fn a_store_operation_inside_another_is_refused_as_invalidated() {
    let store = ArenaStore::default();
    let control = generous();
    let reentrant = Reentrant {
        control: &control,
        inner: generous(),
        store: &store,
        observed: RefCell::new(None),
    };
    let root = store.create_root(&reentrant).unwrap();
    assert_eq!(
        reentrant.observed.borrow().clone(),
        Some(Err(CompilerError::Invalidated))
    );
    assert_eq!(store.counts().roots, 1);
    store.release_root(root);
    assert_eq!(store.counts().roots, 0);
}

#[test]
fn a_refused_lease_stops_its_budget_with_the_store_mutex_unlocked() {
    let store = Arc::new(ArenaStore::default());
    let control = generous();
    let inner = generous();
    let observed = Arc::new(AtomicBool::new(false));
    let callback_observed = Arc::clone(&observed);
    let callback_store = Arc::clone(&store);
    let _registration = inner
        .register_signal(move || {
            callback_observed.store(callback_store.mutex_is_available(), Ordering::SeqCst);
        })
        .unwrap();
    let reentrant = Reentrant {
        control: &control,
        inner,
        store: &store,
        observed: RefCell::new(None),
    };
    let root = store.create_root(&reentrant).unwrap();
    assert_eq!(
        reentrant.observed.borrow().clone(),
        Some(Err(CompilerError::Invalidated))
    );
    assert_eq!(
        reentrant.inner.stop_reason(),
        Some(CompilerError::Invalidated)
    );
    assert!(observed.load(Ordering::SeqCst));
    store.release_root(root);
}

struct Blocking<'a> {
    control: &'a CompilerControl,
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
    blocked: Cell<bool>,
}

impl Budget for Blocking<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        if !self.blocked.replace(true) {
            self.entered.send(()).unwrap();
            self.resume.recv_timeout(Duration::from_secs(10)).unwrap();
        }
        self.control.charge(usage)
    }

    fn poll(&self) -> Result<(), CompilerError> {
        self.control.poll()
    }

    fn stop_error(&self, error: CompilerError) -> CompilerError {
        self.control.stop_error(error)
    }

    fn overflow_error(&self) -> CompilerError {
        self.control.stop_error(self.control.budget_error())
    }
}

#[test]
fn a_release_from_another_thread_waits_for_the_lease_and_then_lands() {
    let store = Arc::new(ArenaStore::default());
    let setup = generous();
    let held = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    let dropped = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    assert_eq!(store.counts().roots, 2);

    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker_store = Arc::clone(&store);
    let worker = std::thread::spawn(move || {
        let control = generous();
        let blocking = Blocking {
            control: &control,
            entered,
            resume,
            blocked: Cell::new(false),
        };
        worker_store
            .retain_source(&blocking, held.root(), &text("a.wzi"), &text(""))
            .unwrap();
        held
    });
    ready.recv_timeout(Duration::from_secs(10)).unwrap();

    let (finished, finish) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        drop(dropped);
        finished.send(()).unwrap();
    });
    assert!(
        finish.recv_timeout(Duration::from_millis(200)).is_err(),
        "the release must wait for the lease"
    );
    assert_eq!(store.counts().roots, 2);
    release.send(()).unwrap();
    finish.recv_timeout(Duration::from_secs(10)).unwrap();
    releaser.join().unwrap();
    let held = worker.join().unwrap();
    assert_eq!((store.counts().roots, store.counts().sources), (1, 1));
    drop(held);
    assert_eq!((store.counts().roots, store.counts().sources), (0, 0));
}
