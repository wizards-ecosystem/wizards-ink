use super::*;

use std::cell::{Cell, RefCell};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use crate::RootDatabase;
use crate::compiler_control::{
    CompilerControl, CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
};
use crate::db::accounting::{
    AnalysisPurpose, AnalysisRole, ArenaCounts, RELEASE_ON_LEASING_THREAD, observe_returns,
};
use crate::db::arena::tests::{Fault, ProbeBudget};
use crate::db::{Db, SourceFile};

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

type OneShot<'value> = &'value dyn Fn(&CompilerRequest, &RootDatabase) -> Result<(), CompilerError>;

/// Releases a root of the store it meters from inside that store's lease.
struct Releasing<'control> {
    control: &'control CompilerControl,
    store: &'control ArenaStore,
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

/// Tries a second store operation, budgeted by `inner`, inside its own lease.
struct Reentrant<'control> {
    control: &'control CompilerControl,
    inner: ProbeBudget,
    store: &'control ArenaStore,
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

struct Blocking<'control> {
    control: &'control CompilerControl,
    entered: mpsc::Sender<()>,
    resume: mpsc::Receiver<()>,
    blocked: Cell<bool>,
}

impl Budget for Blocking<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        if !self.blocked.replace(true) {
            self.entered.send(()).unwrap();
            self.resume.recv().unwrap();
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

/// How a one-shot use of a database ends.
#[derive(Clone, Copy, Debug)]
enum Ending {
    Success,
    Refusal,
    Cancellation,
    Panic,
}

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

fn chain_usage() -> CompilerUsage {
    let store = Arc::new(ArenaStore::default());
    let budget = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &budget).unwrap();
    chain(&store, &budget, root.root()).unwrap();
    budget.usage()
}

fn chain_boundaries() -> (usize, usize) {
    let store = Arc::new(ArenaStore::default());
    let probe = ProbeBudget::new(generous(), Fault::None);
    let root = ScopedRoot::new(Arc::clone(&store), &probe).unwrap();
    chain(&store, &probe, root.root()).unwrap();
    (probe.charges.get(), probe.polls.get())
}

/// The records, roles, roots and cells a store holds.
fn live(counts: ArenaCounts) -> [usize; 7] {
    [
        counts.texts,
        counts.sources,
        counts.modules,
        counts.programs,
        counts.roles,
        counts.roots,
        counts.cache_cells,
    ]
}

/// Runs `user` as a use of a database of its own, ending as `ending` says: a
/// refusal at half the work `bill` took, or a cancellation or a panic as soon
/// as the use holds a source record. Returns the most roots the store held
/// during the use and what it holds after it, and checks that the database
/// serves the next use.
fn end_use(user: OneShot<'_>, ending: Ending, bill: CompilerUsage) -> (usize, [usize; 7]) {
    let db = RootDatabase::default();
    let store = Arc::clone(db.database().arena_store());
    let request = match ending {
        Ending::Refusal => CompilerRequest::new(
            CompilerLimits {
                work: bill.work / 2,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        ),
        _ => CompilerRequest::new(CompilerProfile::default()),
    };
    let peak = Rc::new(Cell::new(0));
    let observed = Rc::clone(&peak);
    let fired = Cell::new(false);
    let handle = request.cancel_handle();
    let observing = observe_returns(move |counts| {
        observed.set(observed.get().max(counts.roots));
        if counts.sources > 0 && !fired.replace(true) {
            match ending {
                Ending::Cancellation => {
                    handle.cancel();
                }
                Ending::Panic => panic!("a panic inside a one-shot use"),
                Ending::Success | Ending::Refusal => {}
            }
        }
    });
    let result = catch_unwind(AssertUnwindSafe(|| user(&request, &db)));
    drop(observing);
    match ending {
        Ending::Success => assert_eq!(result.unwrap(), Ok(())),
        Ending::Refusal => assert!(matches!(
            result.unwrap(),
            Err(CompilerError::BudgetExceeded { .. })
        )),
        Ending::Cancellation => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        Ending::Panic => assert!(result.is_err()),
    }
    let held = live(store.counts());
    let next = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(user(&next, &db), Ok(()));
    assert_eq!(live(store.counts()), held);
    (peak.get(), held)
}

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
fn retention_charges_and_stops_with_the_store_mutex_unlocked() {
    let store = Arc::new(ArenaStore::default());
    let setup = generous();
    let root = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    let watching = |control| {
        let store = Arc::clone(&store);
        ProbeBudget::new(control, Fault::None).watching(move || store.mutex_is_available())
    };
    let refused = watching(control(0, 1_000_000));
    assert!(matches!(
        store.retain_source(&refused, root.root(), &text("a.wzi"), &text("")),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(refused.watched.get() > 0);
    assert_eq!(refused.held.get(), 0);
    assert_eq!(store.counts().sources, 0);
    let retained = watching(generous());
    store
        .retain_source(&retained, root.root(), &text("a.wzi"), &text(""))
        .unwrap();
    assert!(retained.watched.get() > 0);
    assert_eq!(retained.held.get(), 0);
    assert_eq!(store.counts().sources, 1);
}

#[test]
fn a_store_operation_inside_another_is_refused_as_invalidated() {
    let store = ArenaStore::default();
    let control = generous();
    let reentrant = Reentrant {
        control: &control,
        inner: ProbeBudget::new(generous(), Fault::None),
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
    let watched = Arc::clone(&store);
    let reentrant = Reentrant {
        control: &control,
        inner: ProbeBudget::new(generous(), Fault::None)
            .watching(move || watched.mutex_is_available()),
        store: &store,
        observed: RefCell::new(None),
    };
    let root = store.create_root(&reentrant).unwrap();
    assert_eq!(
        reentrant.observed.borrow().clone(),
        Some(Err(CompilerError::Invalidated))
    );
    assert_eq!(
        reentrant.inner.control.stop_reason(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        (reentrant.inner.watched.get(), reentrant.inner.held.get()),
        (1, 0)
    );
    store.release_root(root);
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
    ready.recv().unwrap();

    let (finished, finish) = mpsc::channel();
    let releaser = std::thread::spawn(move || {
        drop(dropped);
        finished.send(()).unwrap();
    });
    // A release that does not wait lands inside this window; the window is the property.
    assert!(
        finish.recv_timeout(Duration::from_millis(200)).is_err(),
        "the release must wait for the lease"
    );
    assert_eq!(store.counts().roots, 2);
    release.send(()).unwrap();
    finish.recv().unwrap();
    releaser.join().unwrap();
    let held = worker.join().unwrap();
    assert_eq!((store.counts().roots, store.counts().sources), (1, 1));
    drop(held);
    assert_eq!((store.counts().roots, store.counts().sources), (0, 0));
}

/// Each one-shot user runs as a use of the database it is given: its requests
/// bind roots private to the use, and the use's guard releases them however
/// the use ends, so the database holds nothing once the call returns or
/// unwinds.
#[test]
fn one_shot_users_release_their_scoped_roots_however_the_use_ends() {
    use crate::fmt::{FormatError, format_file_with_request};
    use crate::project;

    let main = project::analyze_source("main", "main.wzi", "fn main() {}\n".into()).unwrap();
    let modules = project::with_prelude(vec![main]).unwrap();
    let users: [(&str, OneShot<'_>); 5] = [
        ("formatter", &|request: &CompilerRequest,
                        db: &RootDatabase| {
            match format_file_with_request(request, db, "main.wzi", "fn main() {}\n") {
                Ok(_) => Ok(()),
                Err(FormatError::Compiler(error)) => Err(error),
                Err(FormatError::Diagnostics(diagnostics)) => panic!("{diagnostics:?}"),
            }
        }),
        ("merge", &|request: &CompilerRequest, db: &RootDatabase| {
            let base = "fn main() {}\n";
            crate::merge::merge_with_request(request, db, base, "fn main() {}\n\n", base).map(drop)
        }),
        ("analysis", &|request: &CompilerRequest,
                       db: &RootDatabase| {
            project::analyze_source_with_request(request, db, "main", "main.wzi", "".into())
                .map(drop)
        }),
        ("prelude", &|request: &CompilerRequest,
                      db: &RootDatabase| {
            project::with_prelude_with_request(request, db, Vec::new()).map(drop)
        }),
        ("check", &|request: &CompilerRequest, db: &RootDatabase| {
            project::check_modules_with_request(request, db, &modules, 0).map(drop)
        }),
    ];
    for (name, user) in users {
        let measured = CompilerRequest::new(CompilerProfile::default());
        user(&measured, &RootDatabase::default()).unwrap();
        let bill = measured.usage();
        for ending in [
            Ending::Success,
            Ending::Refusal,
            Ending::Cancellation,
            Ending::Panic,
        ] {
            let (peak, held) = end_use(user, ending, bill);
            assert!(peak > 0, "{name}, {ending:?}");
            assert_eq!(held, [0; 7], "{name}, {ending:?}");
        }
    }
}

/// A REPL session runs each entry's compiler work as uses of a database that
/// lives as long as the entry. Through a declaration, an expression, a
/// rejected entry, an entry over three lines and `:source`, no store holds
/// more than one use's root at a time, and the last use leaves its store
/// empty.
#[test]
fn a_repl_session_runs_its_compiler_work_as_uses_one_at_a_time() {
    let peak = Rc::new(Cell::new(0));
    let last = Rc::new(Cell::new(ArenaCounts::default()));
    let observing = observe_returns({
        let (peak, last) = (Rc::clone(&peak), Rc::clone(&last));
        move |counts| {
            peak.set(peak.get().max(counts.roots));
            last.set(counts);
        }
    });
    let input = "fn saved() -> Int { 7 }\nsaved()\nmissing_name\nfn block() -> Int {\n    1\n}\n:source\n:quit\n";
    let mut out = Vec::new();
    crate::repl::run(crate::repl::Repl::new(), &mut input.as_bytes(), &mut out).unwrap();
    drop(observing);
    let out = String::from_utf8(out).unwrap();
    assert!(out.contains("7\n"), "{out}");
    assert!(out.contains("missing_name"), "{out}");
    assert!(out.contains("fn block() -> Int"), "{out}");
    assert_eq!(peak.get(), 1);
    assert_eq!(live(last.get()), [0; 7]);
}

/// A use opened inside another joins it: its requests bind the outer use's
/// roots, what they admit stays until the outer use ends, also when the inner
/// use unwinds, and then it goes.
#[test]
fn a_use_inside_another_joins_it_until_the_outer_use_ends() {
    let db = RootDatabase::default();
    let store = Arc::clone(db.database().arena_store());
    let request = CompilerRequest::new(CompilerProfile::default());
    let held = || {
        let counts = store.counts();
        (counts.roots, counts.sources)
    };
    db.with_database(|outer| {
        let first = SourceFile::new(&request, outer, "outer.wzi".into(), String::new()).unwrap();
        assert_eq!(held(), (1, 1));
        for panics in [false, true] {
            let inner = catch_unwind(AssertUnwindSafe(|| {
                db.with_database(|inner| {
                    let path = format!("inner{}.wzi", u8::from(panics));
                    SourceFile::new(&request, inner, path, String::new()).unwrap();
                    if panics {
                        panic!("the inner use panics");
                    }
                })
            }));
            assert_eq!(inner.is_err(), panics);
        }
        assert_eq!(held(), (1, 3));
        let again = SourceFile::new(&request, outer, "outer.wzi".into(), String::new()).unwrap();
        assert_eq!(again, first);
    });
    assert_eq!(live(store.counts()), [0; 7]);
}

/// The three project helpers a REPL compile runs, with one request on one
/// database. Each as a use of its own, the check analyzes the module and the
/// prelude again, because the earlier uses took their records with them;
/// inside one enclosing use, the helpers' uses join it and every phase of the
/// two modules runs once, and the enclosing use still leaves nothing.
#[test]
fn project_helpers_inside_one_use_compute_each_phase_once() {
    use crate::project;

    let compile = |request: &CompilerRequest, db: &RootDatabase| {
        let source = "fn main() {}\n".to_string();
        let module =
            project::analyze_source_with_request(request, db, "repl", "repl.wzi", source).unwrap();
        let modules = project::with_prelude_with_request(request, db, vec![module]).unwrap();
        project::check_modules_with_request(request, db, &modules, 0).unwrap();
    };
    let phases = |db: &RootDatabase| {
        let counts = db.query_counts();
        (counts.lex, counts.parse, counts.lower, counts.analyze)
    };
    let separate = RootDatabase::default();
    let alone = CompilerRequest::new(CompilerProfile::default());
    compile(&alone, &separate);
    assert_eq!(phases(&separate), (4, 4, 4, 4));

    let joined = RootDatabase::default();
    let together = CompilerRequest::new(CompilerProfile::default());
    joined.with_database(|_| compile(&together, &joined));
    assert_eq!(phases(&joined), (2, 2, 2, 2));
    assert_eq!(live(joined.arena_counts()), [0; 7]);
    let (once, twice) = (together.usage(), alone.usage());
    assert!(once.work < twice.work && once.storage < twice.storage);
}
