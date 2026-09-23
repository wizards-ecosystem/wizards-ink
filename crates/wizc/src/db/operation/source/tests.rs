use std::hash::BuildHasherDefault;

use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile, LOGICAL_SLOT_BYTES};
use crate::db::intern::tests::Collision;

fn request(work: u64, storage: u64) -> Request {
    Request::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

pub(in crate::db::operation) fn bill(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

/// A new text of `bytes` bytes: its copy's work and storage, and its source bytes.
pub(in crate::db::operation) fn copied(bytes: u64) -> CompilerUsage {
    CompilerUsage {
        work: bytes,
        storage: bytes,
        operation_source_bytes: bytes,
        ..CompilerUsage::default()
    }
}

/// A Windows file key folds ASCII case, one unit per component byte.
pub(in crate::db::operation) fn folding(bytes: u64) -> u64 {
    if cfg!(windows) { bytes } else { 0 }
}

/// A record: one unit of work and a node with two slots.
pub(in crate::db::operation) const RECORD_STORAGE: u64 = 64 + 2 * LOGICAL_SLOT_BYTES;
/// The first growth of any table or map, to four slots.
pub(in crate::db::operation) const FOUR_SLOTS: u64 = 4 * LOGICAL_SLOT_BYTES;
/// A bucket opened in a map with room: the lookup and the shell's retirement.
pub(in crate::db::operation) const FRESH_BUCKET_WORK: u64 = (8 + 1) + 1;
/// "" as "p\0": two leading scans, the prefix's retirement and two bytes
/// copied into four, and one empty component.
pub(in crate::db::operation) const EMPTY_CANONICAL_WORK: u64 = 2 + (1 + 2) + (1 + 1);
pub(in crate::db::operation) const EMPTY_CANONICAL_STORAGE: u64 = 4;

/// Admitting "" with an empty text into an empty registry: the entry, the
/// canonical form, the file's and the spelling's fingerprints and lookups,
/// three records with the file's copy, the file table's, its versions' and the
/// spelling table's first slots, two fresh buckets with their maps' first
/// slots, and the commit.
pub(in crate::db::operation) fn empty_admission() -> CompilerUsage {
    let file = "p\0".len() as u64;
    bill(
        1 + EMPTY_CANONICAL_WORK + (file + 2) + 9 + 2 + 9 + 3 + file + 2 * FRESH_BUCKET_WORK + 1,
        EMPTY_CANONICAL_STORAGE + 3 * RECORD_STORAGE + file + 3 * FOUR_SLOTS + 2 * 2 * FOUR_SLOTS,
    )
}

/// Readmitting "" beside the walk over its versions: the entry, the
/// canonical form, the file's fingerprint, lookup, visit and two-byte
/// comparison, the spelling's fingerprint, lookup, visit and empty comparison,
/// the receipt's record, and the commit.
pub(in crate::db::operation) fn known_empty_spelling(version_walk: u64) -> CompilerUsage {
    bill(
        1 + EMPTY_CANONICAL_WORK
            + 4
            + (9 + 1 + (1 + 2 * 2))
            + version_walk
            + 2
            + (9 + 1 + 1)
            + 1
            + 1,
        EMPTY_CANONICAL_STORAGE + RECORD_STORAGE,
    )
}

/// Guarding "": the spelling's fingerprint, lookup, visit and empty
/// comparison, its file, and the walk over the file's versions.
pub(in crate::db::operation) fn empty_spelling_guard(version_walk: u64) -> u64 {
    2 + (9 + 1 + 1) + 1 + version_walk
}

/// A one-byte version's visit and comparison, equal or differing at its byte.
pub(in crate::db::operation) const ONE_BYTE_VERSION: u64 = 1 + (1 + 2);

#[test]
fn empty_admission_has_an_independent_exact_bill_and_stops_before_insertion() {
    let admission = empty_admission();
    let guard = bill(empty_spelling_guard(1 + 1), 0);
    let exact = request(
        admission.work + guard.work,
        admission.storage + guard.storage,
    );
    let admitted = exact.source_admission("", "").unwrap();
    assert_eq!(admitted.file.as_ref(), "p\0");
    assert_eq!(admitted.text.as_ref(), "");
    assert_eq!(exact.control.usage(), admission);
    let guarded = exact.admitted_source("", "").unwrap();
    assert!(Arc::ptr_eq(&admitted.file, &guarded.file));
    assert!(Arc::ptr_eq(&admitted.text, &guarded.text));
    assert_eq!(exact.control.usage(), admission.checked_add(guard).unwrap());
    assert_eq!(guard.storage, 0);
    exact.try_publish().unwrap();

    let stopped_guard = request(admission.work + guard.work - 1, admission.storage);
    stopped_guard.source_admission("", "").unwrap();
    let error = stopped_guard.admitted_source("", "").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    let state = stopped_guard.source_registry().unwrap();
    assert_eq!(state.counts(), (1, 1, 4, 4));
    drop(state);
    assert_eq!(stopped_guard.try_publish(), Err(error));

    for (work, storage) in [
        (admission.work - 1, admission.storage),
        (admission.work, admission.storage - 1),
    ] {
        let stopped = request(work, storage);
        let error = stopped.source_admission("", "").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let state = stopped.source_registry().unwrap();
        let (files, aliases, _, _) = state.counts();
        assert_eq!((files, aliases), (0, 0));
        drop(state);
        assert_eq!(stopped.try_publish(), Err(error));
        let next = request(admission.work, admission.storage);
        next.source_admission("", "").unwrap();
        assert_eq!(next.control.usage(), admission);
    }
}

#[test]
fn source_admission_stops_with_the_registry_mutex_unlocked() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let request = Request::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let sources = Arc::clone(&request.sources);
    let observed = Arc::new(AtomicBool::new(false));
    let callback_observed = Arc::clone(&observed);
    let _registration = request
        .control
        .register_signal(move || {
            callback_observed.store(sources.try_lock().is_ok(), Ordering::SeqCst);
        })
        .unwrap();

    assert!(matches!(
        request.source_admission("main.wzi", ""),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(observed.load(Ordering::SeqCst));
    let sources = request.source_registry().unwrap();
    let (files, aliases, _, _) = sources.counts();
    assert_eq!((files, aliases), (0, 0));
}

#[test]
fn reentrant_and_concurrent_source_registry_leases_invalidate_the_request() {
    use std::sync::mpsc;
    use std::time::Duration;

    let reentrant = Request::new(CompilerProfile::default());
    let lease = reentrant.source_registry().unwrap();
    assert_eq!(
        reentrant.source_admission("main.wzi", "").unwrap_err(),
        CompilerError::Invalidated
    );
    drop(lease);
    assert_eq!(reentrant.poll(), Err(CompilerError::Invalidated));

    let concurrent = Request::new(CompilerProfile::default());
    let shared = concurrent.clone();
    let (entered_tx, entered_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let lease = shared.source_registry().unwrap();
        entered_tx.send(()).unwrap();
        release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        drop(lease);
    });
    entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(
        concurrent.source_admission("main.wzi", "").unwrap_err(),
        CompilerError::Invalidated
    );
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(concurrent.poll(), Err(CompilerError::Invalidated));
}

#[test]
fn repeated_admission_and_versions_share_request_storage_without_refunding() {
    let request = Request::new(CompilerProfile::default());
    let first = request.source_admission("", "x").unwrap();
    let mut expected = empty_admission().checked_add(copied(1)).unwrap();
    assert_eq!(request.control.usage(), expected);
    let repeated = request.clone().source_admission("", "x").unwrap();
    assert!(Arc::ptr_eq(&first.text, &repeated.text));
    // The known version is found, so nothing is copied or charged as source.
    expected = expected
        .checked_add(known_empty_spelling(ONE_BYTE_VERSION))
        .unwrap();
    assert_eq!(request.control.usage(), expected);
    let changed = request.source_admission("", "y").unwrap();
    assert!(Arc::ptr_eq(&first.file, &changed.file));
    assert!(!Arc::ptr_eq(&first.text, &changed.text));
    // "x" differs at its byte, and "y" is copied into the versions' free slots.
    expected = expected
        .checked_add(known_empty_spelling(ONE_BYTE_VERSION))
        .and_then(|usage| usage.checked_add(copied(1)))
        .unwrap();
    assert_eq!(request.control.usage(), expected);
    let sources = request.source_registry().unwrap();
    assert_eq!(sources.counts(), (1, 1, 4, 4));
    assert_eq!(sources.version_capacity(0), 4);
    drop(sources);
    let before = request.control.usage();
    assert_eq!(request.admitted_source("", "x").unwrap(), first);
    assert_eq!(
        request.control.usage().checked_sub(before).unwrap(),
        bill(empty_spelling_guard(ONE_BYTE_VERSION), 0)
    );
    let before = request.control.usage();
    assert_eq!(request.admitted_source("", "y").unwrap(), changed);
    assert_eq!(
        request.control.usage().checked_sub(before).unwrap(),
        bill(empty_spelling_guard(2 * ONE_BYTE_VERSION), 0)
    );
    let before = request.control.usage();
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        request.clone().admitted_source("", "x"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.control.usage(), before);
}

#[test]
fn canonical_aliases_retain_exact_spelling_guards_and_fresh_inputs_require_admission() {
    let request = Request::new(CompilerProfile::default());
    let first = request.source_admission("empty.wzi", "").unwrap();
    let alias = request.source_admission("./empty.wzi", "").unwrap();
    assert_eq!(first, alias);
    assert!(Arc::ptr_eq(&first.file, &alias.file));
    assert!(Arc::ptr_eq(&first.text, &alias.text));
    let file = "p\0empty.wzi".len() as u64;
    // "empty.wzi" as "p\0empty.wzi": nine scanned bytes, two leading scans,
    // the prefix, ten offsets, the component's check and folding, and eleven
    // bytes copied into eleven.
    let direct = 9 + 2 + (1 + 2) + 10 + 1 + folding(9) + file;
    // The first admission: the entry, the canonical form, the file's and the
    // spelling's fingerprints and lookups, three records with the file's and the
    // spelling's copies, two fresh buckets, and the commit.
    let first_bill = bill(
        1 + direct + (file + 2) + 9 + (9 + 2) + 9 + 3 + file + 9 + 2 * FRESH_BUCKET_WORK + 1,
        (4 + 7) + 3 * RECORD_STORAGE + file + 9 + 3 * FOUR_SLOTS + 2 * 2 * FOUR_SLOTS,
    );
    // "./empty.wzi" scans two more bytes, visits twelve offsets and skips its
    // "." component.
    let aliased = 11 + 2 + (1 + 2) + 12 + (1 + 1) + 1 + folding(9) + file;
    // The alias: the entry, the canonical form, the file's fingerprint, lookup,
    // visit and comparison, the empty version's, its own spelling's fingerprint
    // and lookup, two records with the spelling's copy, a fresh bucket in a map
    // with room, and the commit.
    let alias_bill = bill(
        1 + aliased
            + (file + 2)
            + (9 + 1 + (1 + 2 * file))
            + (1 + 1)
            + (11 + 2)
            + 9
            + 2
            + 11
            + FRESH_BUCKET_WORK
            + 1,
        (4 + 7) + 2 * RECORD_STORAGE + 11 + FOUR_SLOTS,
    );
    assert_eq!(
        request.control.usage(),
        first_bill.checked_add(alias_bill).unwrap()
    );
    assert_eq!(request.source_registry().unwrap().counts(), (1, 2, 4, 4));
    // A guard: the spelling's fingerprint, lookup, visit and comparison, its
    // file, and the empty version's visit and comparison.
    for (spelling, bytes) in [("empty.wzi", 9), ("./empty.wzi", 11)] {
        let before = request.control.usage();
        assert_eq!(request.admitted_source(spelling, "").unwrap(), first);
        assert_eq!(
            request.control.usage().checked_sub(before).unwrap(),
            bill((bytes + 2) + (9 + 1 + (1 + 2 * bytes)) + 1 + (1 + 1), 0)
        );
    }
    let before = request.control.usage();
    assert_eq!(
        request.admitted_source("././empty.wzi", ""),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(
        request.control.usage().checked_sub(before).unwrap(),
        bill((13 + 2) + 9, 0)
    );
    let fresh = Request::new(CompilerProfile::default());
    assert_eq!(
        fresh.admitted_source("empty.wzi", ""),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(
        fresh.control.usage(),
        CompilerUsage {
            work: "empty.wzi".len() as u64 + 2 + 9,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn one_source_utf8_limit_precedes_normalization_and_owned_registry_copies() {
    let request = Request::new(
        CompilerLimits {
            source_bytes: 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        request.source_admission("ordinary.wzi", "\u{e9}"),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(request.control.usage(), CompilerUsage::default());
    let sources = request.source_registry().unwrap();
    assert_eq!(sources.counts(), (0, 0, 0, 0));
}

#[test]
fn retained_versions_files_and_aliases_grow_in_metered_steps_without_partial_membership() {
    let versions = Request::new(CompilerProfile::default());
    for text in ["a", "b", "c", "d", "e"] {
        versions.source_admission("", text).unwrap();
    }
    // Each later one-byte version walks the versions before it and is copied;
    // the fifth also moves four versions into eight slots.
    let mut expected = empty_admission().checked_add(copied(1)).unwrap();
    for known in 1..=4 {
        expected = expected
            .checked_add(known_empty_spelling(known * ONE_BYTE_VERSION))
            .and_then(|usage| usage.checked_add(copied(1)))
            .unwrap();
    }
    expected = expected.checked_add(bill(4, FOUR_SLOTS)).unwrap();
    assert_eq!(versions.control.usage(), expected);
    let state = versions.source_registry().unwrap();
    assert_eq!(state.counts(), (1, 1, 4, 4));
    assert_eq!(state.version_capacity(0), 8);
    drop(state);

    let stopped = request(expected.work - 1, expected.storage);
    for text in ["a", "b", "c", "d"] {
        stopped.source_admission("", text).unwrap();
    }
    assert!(matches!(
        stopped.source_admission("", "e"),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let state = stopped.source_registry().unwrap();
    assert_eq!(state.version_capacity(0), 8);
    assert!(state.admitted_versions(0) == 4);
    assert_eq!(stopped.control.usage().storage, expected.storage);
    drop(state);

    let files = Request::new(CompilerProfile::default());
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        files.source_admission(path, "").unwrap();
    }
    assert_eq!(files.control.usage(), five_files());
    let state = files.source_registry().unwrap();
    assert_eq!(state.counts(), (5, 5, 8, 8));
}

/// Admitting "aa" through "ee" with empty texts into one registry. Each
/// spelling becomes a four-byte file: two scanned bytes, two leading scans,
/// the prefix, three offsets, and the component's check, folding and two bytes
/// copied beside the prefix. Each admission pays the entry, the canonical form,
/// the file's and the spelling's fingerprints and lookups, three records with
/// the file's and the spelling's copies, the versions' first slots, two fresh
/// buckets and the commit; the first also opens the file and spelling tables
/// and both bucket maps, and the fifth moves those four from four slots to eight.
pub(in crate::db::operation) fn five_files() -> CompilerUsage {
    let canonical = 2 + 2 + (1 + 2) + 3 + 1 + folding(2) + 2;
    let file = "p\0aa".len() as u64;
    let each = bill(
        1 + canonical + (file + 2) + 9 + (2 + 2) + 9 + 3 + file + 2 + 2 * FRESH_BUCKET_WORK + 1,
        4 + 3 * RECORD_STORAGE + file + 2 + FOUR_SLOTS + 2 * FOUR_SLOTS,
    );
    let mut total = bill(4 * 4, 2 * 4 * FOUR_SLOTS);
    for _ in 0..5 {
        total = total.checked_add(each).unwrap();
    }
    total
}

/// A registry holding `main.wzi` and then `mail.wzi`, and the second admission's bill.
fn two_files<S: BuildHasher + Default>() -> (SourceRegistry<S>, CompilerUsage) {
    let mut sources = SourceRegistry::<S>::default();
    let setup = CompilerControl::new(CompilerProfile::default());
    sources.admit(&setup, "main.wzi", "").unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    sources.admit(&budget, "mail.wzi", "").unwrap();
    (sources, budget.usage())
}

#[test]
fn colliding_files_and_spellings_resolve_by_metered_byte_equality() {
    let (colliding, colliding_bill) = two_files::<BuildHasherDefault<Collision>>();
    let (plain, plain_bill) = two_files::<RandomState>();
    assert_eq!(colliding.counts(), (2, 2, 4, 4));
    assert_eq!(
        (colliding.file_buckets.len(), colliding.alias_buckets.len()),
        (1, 1)
    );
    assert_eq!(
        (plain.file_buckets.len(), plain.alias_buckets.len()),
        (2, 2)
    );
    // Colliding, the admission visits the other canonical file and spelling and
    // compares each up to its differing byte, the sixth of "p\0main.wzi" and the
    // fourth of "main.wzi"; spread, it opens two buckets instead, each a
    // retired shell and four slots.
    assert_eq!(
        colliding_bill.work,
        plain_bill.work + (1 + (1 + 2 * 6)) + (1 + (1 + 2 * 4)) - 2
    );
    assert_eq!(
        colliding_bill.storage + 2 * 4 * LOGICAL_SLOT_BYTES,
        plain_bill.storage
    );

    // The spelling's fingerprint and bucket lookup, a visit and comparison per
    // spelling up to the match, the alias's file, and the empty version's visit
    // and comparison.
    for (path, file, spellings) in [
        ("main.wzi", "p\0main.wzi", 1 + (1 + 2 * 8)),
        (
            "mail.wzi",
            "p\0mail.wzi",
            (1 + (1 + 2 * 4)) + (1 + (1 + 2 * 8)),
        ),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let guarded = colliding.guard(&budget, path, "").unwrap();
        assert_eq!(guarded.file.as_ref(), file);
        assert_eq!(
            budget.usage(),
            CompilerUsage {
                work: (8 + 2) + (8 + 1) + spellings + 1 + (1 + 1),
                ..CompilerUsage::default()
            }
        );
    }
}
