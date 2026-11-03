use super::*;

use std::fmt;

use crate::compiler_control::{CompilerLimits, CompilerProfile, LOGICAL_SLOT_BYTES};
use crate::db::Database;
use crate::db::accounting::{AnalysisPurpose, PhaseKey};

/// A record: one unit of work and a node with two slots.
pub(super) const RECORD_STORAGE: u64 = 64 + 2 * LOGICAL_SLOT_BYTES;

/// The first growth of any table or map, to four slots.
pub(super) const FOUR_SLOTS: u64 = 4 * LOGICAL_SLOT_BYTES;

/// A bucket opened in a map with room: the lookup and the shell's retirement.
pub(super) const FRESH_BUCKET_WORK: u64 = (8 + 1) + 1;

/// A one-byte version's visit and comparison, equal or differing at its byte.
pub(super) const ONE_BYTE_VERSION: u64 = 1 + (1 + 2);

type ProbeState = Mutex<RequestState<LeaseDropProbe>>;

struct LeaseDropProbe {
    state: Arc<Mutex<Option<std::sync::Weak<ProbeState>>>>,
    dropped_unlocked: Arc<std::sync::atomic::AtomicBool>,
}

impl Drop for LeaseDropProbe {
    fn drop(&mut self) {
        use std::sync::atomic::Ordering;

        let state = self
            .state
            .lock()
            .unwrap()
            .as_ref()
            .and_then(std::sync::Weak::upgrade);
        if let Some(state) = state {
            self.dropped_unlocked
                .store(state.try_lock().is_ok(), Ordering::SeqCst);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Exit {
    Success,
    Error,
    Cancellation,
    Panic,
}

pub(super) struct AliasBoundary<'control> {
    pub(super) control: &'control CompilerControl,
    pub(super) calls: std::cell::Cell<usize>,
    pub(super) stop: Option<(usize, u8)>,
}

impl AliasBoundary<'_> {
    fn step(&self) -> Result<(), CompilerError> {
        let call = self.calls.get() + 1;
        self.calls.set(call);
        if let Some((stop, mode)) = self.stop
            && call == stop
        {
            match mode {
                0 => return Err(self.control.stop_error(CompilerError::Invalidated)),
                1 => {
                    self.control.cancel_handle().cancel();
                }
                _ => panic!("alias admission boundary"),
            }
        }
        self.control.poll()
    }
}

impl Budget for AliasBoundary<'_> {
    fn charge(&self, usage: CompilerUsage) -> Result<(), CompilerError> {
        self.step()?;
        self.control.charge(usage)
    }
    fn poll(&self) -> Result<(), CompilerError> {
        self.step()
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

fn poll(db: &dyn Db) -> Result<(), CompilerError> {
    context(db).request.control.poll()
}

fn role() -> AnalysisRole {
    AnalysisRole {
        root: "main.wzi".into(),
        purpose: AnalysisPurpose::Check,
    }
}

fn speculative_role() -> AnalysisRole {
    AnalysisRole {
        root: "main.wzi".into(),
        purpose: AnalysisPurpose::Speculation {
            selection: "completion".into(),
        },
    }
}

fn role_handle(request: &Request, bound: &Bound) -> RoleHandle {
    bound
        .store()
        .retain_role(request.control(), bound.root(), &role())
        .unwrap()
}

fn lex_key(request: &Request, bound: &Bound) -> PhaseKey {
    PhaseKey::Lex(
        bound
            .store()
            .retain_source(
                request.control(),
                bound.root(),
                &Arc::from("main.wzi"),
                &Arc::from(""),
            )
            .unwrap(),
    )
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

fn ordinary_work(db: &dyn Db) -> Result<u32, CompilerError> {
    context(db).request.control.charge(CompilerUsage {
        work: 2,
        ..CompilerUsage::default()
    })?;
    Ok(7)
}

pub(super) fn bill(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

/// A new text of `bytes` bytes: its copy's work and storage, and its source bytes.
pub(super) fn copied(bytes: u64) -> CompilerUsage {
    CompilerUsage {
        work: bytes,
        storage: bytes,
        operation_source_bytes: bytes,
        ..CompilerUsage::default()
    }
}

/// A Windows file key folds ASCII case, one unit per component byte.
pub(super) fn folding(bytes: u64) -> u64 {
    if cfg!(windows) { bytes } else { 0 }
}

/// A spelling of an unheld file with an empty text: entry, find, two records, a bucket, commit.
pub(super) fn fresh_file(canonical: CompilerUsage, file: u64, opened: bool) -> CompilerUsage {
    canonical
        .checked_add(bill(
            1 + (file + 2) + 9 + 2 + file + FRESH_BUCKET_WORK + 1,
            2 * RECORD_STORAGE + file + 2 * FOUR_SLOTS + if opened { 2 * FOUR_SLOTS } else { 0 },
        ))
        .unwrap()
}

/// Admitting "" with an empty text into an empty registry.
pub(super) fn empty_admission() -> CompilerUsage {
    fresh_file(empty_canonical(), "p\0".len() as u64, true)
}

/// Readmitting "" beside the walk: entry, canonical form, the file's find, receipt and commit.
pub(super) fn known_empty_spelling(version_walk: u64) -> CompilerUsage {
    empty_canonical()
        .checked_add(bill(
            1 + 4 + (9 + 1 + (1 + 2 * 2)) + version_walk + 1 + 1,
            RECORD_STORAGE,
        ))
        .unwrap()
}

/// "aa" through "ee", empty: the first opens the table and map, the fifth moves both to eight.
pub(super) fn five_files() -> CompilerUsage {
    let canonical = bill(2 + 2 + (1 + 2) + 3 + 1 + folding(2) + 2, 4);
    let file = "p\0aa".len() as u64;
    let mut total = fresh_file(canonical, file, true)
        .checked_add(bill(2 * 4, 2 * FOUR_SLOTS))
        .unwrap();
    for _ in 1..5 {
        total = total
            .checked_add(fresh_file(canonical, file, false))
            .unwrap();
    }
    total
}

/// "" as "p\0": two scans, the prefix's retirement, two bytes into four, one empty component.
fn empty_canonical() -> CompilerUsage {
    bill(2 + (1 + 2) + (1 + 1), 4)
}

#[test]
fn speculative_checks_count_semantic_work_without_live_query_misses() {
    let db = crate::db::RootDatabase::default();
    let request = Request::new(CompilerProfile::default());
    let file = ModuleFile::new(
        &request,
        db.database(),
        "main.wzi",
        "fn main() { let candidate = 1 }",
        "main",
    )
    .unwrap();
    let program = crate::db::Program::new(&request, db.database(), &[file], 0).unwrap();
    let (checked, _) = request
        .checked_program_for_role(db.database(), program, &speculative_role())
        .unwrap();
    assert!(!checked.checked.has_errors());
    assert_eq!(db.query_counts(), crate::db::QueryCounts::default());
    let speculative = db.semantic_query_counts();
    assert!(speculative.inference_executions > 0);
    assert!(speculative.linearity_executions > 0);
    let (warm, _) = request
        .checked_program_for_role(db.database(), program, &speculative_role())
        .unwrap();
    assert!(Arc::ptr_eq(&checked, &warm));
    assert_eq!(db.semantic_query_counts(), speculative);
    request.try_publish().unwrap();

    let live = Request::new(CompilerProfile::default());
    let file = ModuleFile::new(
        &live,
        db.database(),
        "main.wzi",
        "fn main() { let published = 2 }",
        "main",
    )
    .unwrap();
    let program = crate::db::Program::new(&live, db.database(), &[file], 0).unwrap();
    let (checked, _) = live
        .checked_program_for_role(db.database(), program, &role())
        .unwrap();
    assert!(!checked.checked.has_errors());
    let counts = db.query_counts();
    assert!(counts.lex > 0 && counts.parse > 0 && counts.lower > 0);
    assert!(counts.analyze > 0 && counts.check > 0);
    assert!(db.semantic_query_counts().inference_executions > speculative.inference_executions);
    assert!(db.semantic_query_counts().linearity_executions > speculative.linearity_executions);
    live.try_publish().unwrap();
}

#[test]
fn speculative_operation_classification_is_restored_on_every_exit() {
    for exit in 0..4 {
        let db = Database::default();
        let request = Request::new(CompilerProfile::default());
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            run(&db, &request, &speculative_role(), || {
                assert!(context(&db).speculative);
                match exit {
                    0 => Ok(()),
                    1 => Err(CompilerError::Invalidated),
                    2 => {
                        assert!(request.cancel_handle().cancel());
                        request.poll()
                    }
                    _ => panic!("speculative callback failed"),
                }
            })
        }));
        match exit {
            0 => assert_eq!(result.unwrap(), Ok(())),
            1 => assert_eq!(result.unwrap(), Err(CompilerError::Invalidated)),
            2 => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
            _ => assert!(result.is_err()),
        }
        assert!(db.operation_context().active.borrow().is_none());
        assert!(!request.operating.load(Ordering::Acquire));
        let next = Request::new(CompilerProfile::default());
        run(&db, &next, &role(), || {
            assert!(!context(&db).speculative);
            Ok(())
        })
        .unwrap();
        next.try_publish().unwrap();
    }
}

#[test]
fn boxed_ledger_admission_is_exact_and_reuses_its_owner() {
    let measured_db = Database::default();
    let measured = Request::new(CompilerProfile::default());
    let bound = measured.bind(&measured_db).unwrap();
    let usage = measured.usage();
    let again = measured.bind(&measured_db).unwrap();
    assert!(Arc::ptr_eq(&bound.ledger, &again.ledger));
    assert_eq!(measured.usage().storage, usage.storage);
    for (work, storage, succeeds) in [
        (usage.work, usage.storage, true),
        (usage.work - 1, usage.storage, false),
        (usage.work, usage.storage - 1, false),
    ] {
        let db = Database::default();
        let request = Request::new(
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let result = request.bind(&db);
        if succeeds {
            assert!(result.is_ok());
            assert_eq!(request.usage(), usage);
        } else {
            let error = result.err().unwrap();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.bind(&db).err(), Some(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
            assert_eq!(db.arena_store().counts().roots, 0);
        }
    }
}

#[test]
fn ledger_leases_return_state_after_success_refusal_and_cancellation() {
    let db = Database::default();
    let exact = Request::new(CompilerProfile::default());
    let bound = exact.bind(&db).unwrap();
    let role = role_handle(&exact, &bound);
    let key = lex_key(&exact, &bound);
    for _ in 0..2 {
        assert!(bound.ledger().unwrap().lookup(role, key).unwrap().is_none());
    }

    let refused = Request::new(
        CompilerLimits {
            diagnostics: 0,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    let bound = refused.bind(&db).unwrap();
    let role = role_handle(&refused, &bound);
    let key = lex_key(&refused, &bound);
    let account = bound.ledger().unwrap().begin(role, key).unwrap();
    let error = bound
        .ledger()
        .unwrap()
        .precharge(
            &account,
            CompilerUsage {
                diagnostics: 1,
                ..CompilerUsage::default()
            },
        )
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.control.usage().diagnostics, 0);
    assert_eq!(bound.ledger().err(), Some(error.clone()));
    assert_eq!(refused.try_publish(), Err(error));

    let cancelled = Request::new(CompilerProfile::default());
    let bound = cancelled.bind(&db).unwrap();
    let role = role_handle(&cancelled, &bound);
    let key = lex_key(&cancelled, &bound);
    let handle = cancelled.cancel_handle();
    let lease = bound.ledger().unwrap();
    assert!(handle.cancel());
    let error = lease
        .lookup(role, key)
        .err()
        .expect("a cancelled ledger lookup");
    drop(lease);
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(bound.ledger().err(), Some(error.clone()));
    assert_eq!(cancelled.try_publish(), Err(error));
}

#[test]
fn reentrant_ledger_lease_invalidates_the_request() {
    let db = Database::default();
    let request = Request::new(CompilerProfile::default());
    let bound = request.bind(&db).unwrap();
    let lease = bound.ledger().unwrap();
    assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
    drop(lease);
    assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
}

#[test]
fn concurrent_ledger_lease_invalidates_the_request() {
    use std::sync::mpsc;

    let db = Database::default();
    let request = Request::new(CompilerProfile::default());
    let bound = request.bind(&db).unwrap();
    let shared = bound.clone();
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let lease = shared.ledger().unwrap();
        entered.send(()).unwrap();
        resume.recv().unwrap();
        drop(lease);
    });
    ready.recv().unwrap();
    assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
    release.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    assert_eq!(bound.ledger().err(), Some(CompilerError::Invalidated));
}

#[test]
fn a_request_binds_each_database_once_and_releases_its_roots_when_dropped() {
    let first = Database::default();
    let second = Database::default();
    let request = Request::new(CompilerProfile::default());
    let clone = request.clone();
    let bound = request.bind(&first).unwrap();
    let again = clone.bind(&first).unwrap();
    assert_eq!(bound.root(), again.root());
    assert!(Arc::ptr_eq(&bound.ledger, &again.ledger));
    let other = request.bind(&second).unwrap();
    assert!(!Arc::ptr_eq(&other.ledger, &bound.ledger));
    assert_eq!(first.arena_store().counts().roots, 1);
    assert_eq!(second.arena_store().counts().roots, 1);
    lex_key(&request, &bound);
    assert_eq!(first.arena_store().counts().sources, 1);
    drop((bound, again, other));
    drop(request);
    assert_eq!(first.arena_store().counts().roots, 1);
    drop(clone);
    let counts = first.arena_store().counts();
    assert_eq!((counts.roots, counts.sources, counts.texts), (0, 0, 0));
    assert_eq!(second.arena_store().counts().roots, 0);
}

#[test]
fn a_stopped_request_cannot_bind_and_binding_charges_its_root() {
    let db = Database::default();
    let warm = Request::new(CompilerProfile::default());
    warm.bind(&db).unwrap();
    let measured = Request::new(CompilerProfile::default());
    measured.bind(&db).unwrap();
    let usage = measured.usage();
    assert!(usage.work > 0 && usage.storage > 0);
    assert!(warm.usage().storage > usage.storage);
    let exact = Request::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    exact.bind(&db).unwrap();
    assert_eq!(exact.usage(), usage);
    let one_under = Request::new(
        CompilerLimits {
            storage: usage.storage - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        one_under.bind(&db).err(),
        Some(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(db.arena_store().counts().roots, 3);
    let cancelled = Request::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(cancelled.bind(&db).err(), Some(CompilerError::Cancelled));
    assert_eq!(db.arena_store().counts().roots, 3);
}

#[test]
fn a_panicking_lease_poisons_state_and_drops_its_value_unlocked() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let control = CompilerControl::new(CompilerProfile::default());
    let state_link = Arc::new(Mutex::new(None));
    let dropped_unlocked = Arc::new(AtomicBool::new(false));
    let state = Arc::new(Mutex::new(RequestState::Ready(LeaseDropProbe {
        state: Arc::clone(&state_link),
        dropped_unlocked: Arc::clone(&dropped_unlocked),
    })));
    *state_link.lock().unwrap() = Some(Arc::downgrade(&state));

    let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
        let _lease = RequestLease::take(&control, &state).unwrap();
        panic!("lease panic");
    }));
    assert!(result.is_err());
    assert!(dropped_unlocked.load(Ordering::SeqCst));
    assert!(matches!(*state.lock().unwrap(), RequestState::Poisoned));
    assert_eq!(control.poll(), Err(CompilerError::Invalidated));
    assert_eq!(
        RequestLease::take(&control, &state).err(),
        Some(CompilerError::Invalidated)
    );
}

#[test]
fn request_vec_push_has_exact_success_and_sticky_refusal_boundaries() {
    let exact = Request::new(
        CompilerLimits {
            work: 1,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut values = Vec::new();
    let mut capacity = 0;
    exact.push_vec(&mut values, &mut capacity, 7).unwrap();
    assert_eq!(values, vec![7]);
    assert_eq!(capacity, 4);
    assert_eq!(exact.usage().work, 1);
    assert_eq!(
        exact.usage().storage,
        4 * crate::compiler_control::LOGICAL_SLOT_BYTES
    );
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: 0,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 1,
            storage: 4 * crate::compiler_control::LOGICAL_SLOT_BYTES - 1,
            ..CompilerLimits::V1
        },
    ] {
        let refused = Request::new(limits.validate().unwrap());
        let mut values = Vec::new();
        let mut capacity = 0;
        let error = refused.push_vec(&mut values, &mut capacity, 7).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(values.is_empty());
        assert_eq!(capacity, 0);
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
        assert!(refused.usage().work <= limits.work);
        assert!(refused.usage().storage <= limits.storage);
    }
}

#[test]
fn public_materialization_helpers_preserve_exact_request_limits() {
    let exact = Request::new(
        CompilerLimits {
            work: 17,
            storage: 4,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    exact.lookup(3).unwrap();
    exact.sort(2, 3).unwrap();
    assert_eq!(exact.format_text(format_args!("abc")).unwrap(), "abc");
    assert_eq!(exact.usage().work, 17);
    assert_eq!(exact.usage().storage, 4);
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: 16,
            storage: 4,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 17,
            storage: 3,
            ..CompilerLimits::V1
        },
    ] {
        let refused = Request::new(limits.validate().unwrap());
        let result = (|| {
            refused.lookup(3)?;
            refused.sort(2, 3)?;
            refused.format_text(format_args!("abc"))
        })();
        let error = result.unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
        assert!(refused.usage().work <= limits.work);
        assert!(refused.usage().storage <= limits.storage);
    }
}

#[test]
fn public_format_text_has_exact_success_and_native_failure_boundaries() {
    struct Writes;

    impl fmt::Display for Writes {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("x")
        }
    }

    struct RefusesAfterWrite;

    impl fmt::Display for RefusesAfterWrite {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("x")?;
            Err(fmt::Error)
        }
    }

    struct PanicsAfterWrite;

    impl fmt::Display for PanicsAfterWrite {
        fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            formatter.write_str("x")?;
            panic!("formatter panicked after writing")
        }
    }

    let limits = CompilerLimits {
        work: 1,
        storage: 4,
        ..CompilerLimits::V1
    };
    let exact = Request::new(limits.validate().unwrap());
    assert_eq!(exact.format_text(format_args!("{Writes}")), Ok("x".into()));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 1,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let invalid = Request::new(limits.validate().unwrap());
    assert_eq!(
        invalid.format_text(format_args!("{RefusesAfterWrite}")),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(
        invalid.usage(),
        CompilerUsage {
            work: 1,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(invalid.poll(), Err(CompilerError::Invalidated));
    assert_eq!(invalid.try_publish(), Err(CompilerError::Invalidated));

    let panicking = Request::new(limits.validate().unwrap());
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = panicking.format_text(format_args!("{PanicsAfterWrite}"));
    }));
    assert!(result.is_err());
    assert_eq!(
        panicking.usage(),
        CompilerUsage {
            work: 1,
            storage: 4,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(panicking.poll(), Err(CompilerError::Invalidated));
    assert_eq!(panicking.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn public_container_and_failure_helpers_share_the_sticky_request_boundary() {
    let exact = Request::new(
        CompilerLimits {
            storage: 2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
                + crate::compiler_control::LOGICAL_NODE_BYTES,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut map = HashMap::<u8, u8>::new();
    let mut map_capacity = 0;
    exact.reserve_map(&mut map, &mut map_capacity, 1).unwrap();
    let mut set = HashSet::<u8>::new();
    let mut set_capacity = 0;
    exact.reserve_set(&mut set, &mut set_capacity, 1).unwrap();
    exact.nodes(1).unwrap();
    assert_eq!((map_capacity, set_capacity), (4, 4));
    assert_eq!(
        exact.usage().storage,
        2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
            + crate::compiler_control::LOGICAL_NODE_BYTES
    );
    exact.try_publish().unwrap();

    let refused = Request::new(
        CompilerLimits {
            storage: 2 * 4 * crate::compiler_control::LOGICAL_SLOT_BYTES
                + crate::compiler_control::LOGICAL_NODE_BYTES
                - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let mut map = HashMap::<u8, u8>::new();
    let mut map_capacity = 0;
    refused.reserve_map(&mut map, &mut map_capacity, 1).unwrap();
    let mut set = HashSet::<u8>::new();
    let mut set_capacity = 0;
    refused.reserve_set(&mut set, &mut set_capacity, 1).unwrap();
    let error = refused.nodes(1).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(refused.poll(), Err(error.clone()));
    assert_eq!(refused.try_publish(), Err(error));

    let failed = Request::new(CompilerProfile::default());
    assert_eq!(
        failed.fail(CompilerError::Invalidated),
        CompilerError::Invalidated
    );
    assert_eq!(failed.poll(), Err(CompilerError::Invalidated));
    assert_eq!(failed.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn a_remembered_input_grows_the_cache_exactly_and_refuses_one_unit_short() {
    use crate::compiler_control::LOGICAL_SLOT_BYTES;

    let exact = limited(8 + 1, 4 * LOGICAL_SLOT_BYTES);
    let mut known = HashMap::new();
    let mut capacity = 0;
    remember(&exact, &mut known, &mut capacity, 1_u32, 7_u32).unwrap();
    assert_eq!((known.len(), capacity), (1, 4));
    assert_eq!(
        exact.usage(),
        CompilerUsage {
            work: 8 + 1,
            storage: 4 * LOGICAL_SLOT_BYTES,
            ..CompilerUsage::default()
        }
    );
    let again = limited(8 + 1, 0);
    remember(&again, &mut known, &mut capacity, 1, 7).unwrap();
    assert_eq!((known.len(), capacity), (1, 4));

    for (work, storage) in [
        (8, 4 * LOGICAL_SLOT_BYTES),
        (8 + 1, 4 * LOGICAL_SLOT_BYTES - 1),
    ] {
        let short = limited(work, storage);
        let mut known = HashMap::<u32, u32>::new();
        let mut capacity = 0;
        let error = remember(&short, &mut known, &mut capacity, 1, 7).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!((known.len(), capacity), (0, 0));
        assert_eq!(short.poll(), Err(error));
    }
}

#[test]
fn a_conflicting_input_handle_invalidates_and_keeps_the_first() {
    let control = CompilerControl::new(CompilerProfile::default());
    let mut known = HashMap::new();
    let mut capacity = 0;
    remember(&control, &mut known, &mut capacity, 1_u32, 7_u32).unwrap();
    assert_eq!(
        remember(&control, &mut known, &mut capacity, 1, 8),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(known.get(&1), Some(&7));
    assert_eq!(control.poll(), Err(CompilerError::Invalidated));
}

#[test]
fn cancellation_or_a_panic_at_each_input_cache_boundary_leaves_no_entry() {
    use crate::db::tests::{Fault, ProbeBudget};

    let generous = || CompilerControl::new(CompilerProfile::default());
    let probe = ProbeBudget::new(generous(), Fault::None);
    remember(&probe, &mut HashMap::new(), &mut 0, 1_u32, 7_u32).unwrap();
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let probe = ProbeBudget::new(generous(), fault);
        let mut known = HashMap::<u32, u32>::new();
        let mut capacity = 0;
        let result = std::panic::catch_unwind(AssertUnwindSafe(|| {
            remember(&probe, &mut known, &mut capacity, 1, 7)
        }));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        assert!(known.is_empty());
    }
}

#[test]
fn an_operation_forgets_the_inputs_it_was_seeded_with_however_it_ends() {
    for exit in [Exit::Success, Exit::Error, Exit::Cancellation, Exit::Panic] {
        let db = Database::default();
        let setup = Request::new(CompilerProfile::default());
        let file = crate::db::SourceFile::new(&setup, &db, "main.wzi", "").unwrap();
        let first = Request::new(CompilerProfile::default());
        first.admit_source_input(&db, file).unwrap();
        let ended = std::panic::catch_unwind(AssertUnwindSafe(|| {
            run(&db, &first, &role(), || {
                seed_source(&db, file)?;
                assert_eq!(seeded_source(&db, file)?, file.0);
                match exit {
                    Exit::Success => Ok(()),
                    Exit::Error => Err(CompilerError::Invalidated),
                    Exit::Cancellation => {
                        assert!(first.cancel_handle().cancel());
                        first.poll()
                    }
                    Exit::Panic => panic!("the operation panics"),
                }
            })
        }));
        match exit {
            Exit::Success => assert_eq!(ended.unwrap(), Ok(())),
            Exit::Error => assert_eq!(ended.unwrap(), Err(CompilerError::Invalidated)),
            Exit::Cancellation => assert_eq!(ended.unwrap(), Err(CompilerError::Cancelled)),
            Exit::Panic => assert!(ended.is_err()),
        }
        let next = Request::new(CompilerProfile::default());
        let inputs = run(&db, &next, &role(), || {
            let inputs = db.operation_context().inputs.borrow();
            Ok((
                inputs.sources.len(),
                inputs.sources_capacity,
                inputs.modules.len(),
                inputs.modules_capacity,
            ))
        });
        assert_eq!(inputs, Ok((0, 0, 0, 0)), "{exit:?}");
    }
}

/// The warm-up request stays alive so later requests find role and root capacity in place.
#[test]
fn a_budget_stop_leaves_the_database_handle_ready_for_a_new_operation() {
    let db = Database::default();
    let warm = Request::new(CompilerProfile::default());
    assert_eq!(run(&db, &warm, &role(), || ordinary_work(&db)), Ok(7));
    let measured = Request::new(CompilerProfile::default());
    assert_eq!(run(&db, &measured, &role(), || ordinary_work(&db)), Ok(7));
    let full = measured.control().usage().work;
    let limited = Request::new(
        CompilerLimits {
            work: full - 1,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    let first = run(&db, &limited, &role(), || ordinary_work(&db));
    assert_eq!(first, Err(limited.control().stop_reason().unwrap()));

    let next = Request::new(CompilerProfile::default());
    assert_eq!(run(&db, &next, &role(), || ordinary_work(&db)), Ok(7));
    assert_eq!(next.control().usage().work, full);
}

#[test]
fn a_retired_handle_cannot_cancel_the_next_operation_on_the_same_database() {
    let db = Database::default();
    let first = Request::new(CompilerProfile::default());
    let old_handle = first.control().cancel_handle();
    assert_eq!(run(&db, &first, &role(), || poll(&db)), Ok(()));

    let next = Request::new(CompilerProfile::default());
    assert_eq!(
        run(&db, &next, &role(), || {
            assert!(old_handle.cancel());
            poll(&db)
        }),
        Ok(())
    );
    assert_eq!(
        first.control().stop_reason(),
        Some(CompilerError::Cancelled)
    );
    assert_eq!(next.control().stop_reason(), None);
}

#[test]
fn an_active_database_binding_rejects_a_second_operation() {
    let db = Database::default();
    let first = Request::new(CompilerProfile::default());
    let bound = first.bind(&db).unwrap();
    let role_handle = role_handle(&first, &bound);
    let entered = db
        .operation_context()
        .enter(&first, bound, role_handle, false)
        .unwrap();
    let next = Request::new(CompilerProfile::default());
    let called = std::cell::Cell::new(false);
    assert_eq!(
        run(&db, &next, &role(), || {
            called.set(true);
            Ok(())
        }),
        Err(CompilerError::Invalidated)
    );
    assert!(!called.get());
    drop(entered);
}

#[test]
fn an_operation_inside_another_on_the_same_thread_is_refused() {
    let outer_db = Database::default();
    let inner_db = Database::default();
    let outer = Request::new(CompilerProfile::default());
    let inner = Request::new(CompilerProfile::default());
    let called = std::cell::Cell::new(false);
    let finished = run(&outer_db, &outer, &role(), || {
        let nested = run(&inner_db, &inner, &role(), || {
            called.set(true);
            Ok(())
        });
        assert_eq!(nested, Err(CompilerError::Invalidated));
        poll(&outer_db)
    });
    assert_eq!(finished, Ok(()));
    assert!(!called.get());
    assert_eq!(inner.try_publish(), Err(CompilerError::Invalidated));
    outer.try_publish().unwrap();
    let next = Request::new(CompilerProfile::default());
    assert_eq!(run(&inner_db, &next, &role(), || poll(&inner_db)), Ok(()));
}

#[test]
fn a_panicking_operation_frees_its_thread_and_its_database() {
    let db = Database::default();
    let panicking = Request::new(CompilerProfile::default());
    let unwound = std::panic::catch_unwind(AssertUnwindSafe(|| {
        run(&db, &panicking, &role(), || -> Result<(), CompilerError> {
            panic!("the operation panics")
        })
    }));
    assert!(unwound.is_err());
    let next = Request::new(CompilerProfile::default());
    assert_eq!(run(&db, &next, &role(), || poll(&db)), Ok(()));
}

#[test]
fn a_published_request_polls_invalidated_while_its_control_reads_no_stop() {
    let request = Request::new(CompilerProfile::default());
    request.try_publish().unwrap();
    assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    assert_eq!(request.control().poll(), Ok(()));
}

#[test]
fn a_published_request_cannot_start_another_analysis() {
    let db = Database::default();
    let request = Request::new(CompilerProfile::default());
    request.control().try_publish().unwrap();
    let called = std::cell::Cell::new(false);
    assert_eq!(
        run(&db, &request, &role(), || {
            called.set(true);
            Ok(())
        }),
        Err(CompilerError::Invalidated)
    );
    assert!(!called.get());
    let next = Request::new(CompilerProfile::default());
    assert_eq!(run(&db, &next, &role(), || poll(&db)), Ok(()));
}

#[test]
fn overlapping_bindings_stop_the_shared_request_before_publication() {
    use std::sync::mpsc;

    let request = Request::new(CompilerProfile::default());
    let shared = request.clone();
    let (entered, ready) = mpsc::channel();
    let (release, resume) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let db = Database::default();
        run(&db, &shared, &role(), || {
            entered.send(()).unwrap();
            resume.recv().unwrap();
            poll(&db)
        })
    });
    ready.recv().unwrap();
    let db = Database::default();
    let called = std::cell::Cell::new(false);
    let second = run(&db, &request, &role(), || {
        called.set(true);
        Ok(())
    });
    release.send(()).unwrap();
    let first = worker.join().unwrap();
    assert_eq!(second, Err(CompilerError::Invalidated));
    assert_eq!(first, Err(CompilerError::Invalidated));
    assert!(!called.get());
    assert_eq!(
        request.control().try_publish(),
        Err(CompilerError::Invalidated)
    );
}
