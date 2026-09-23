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
/// A one-byte version's visit and comparison, equal or differing at its byte.
pub(in crate::db::operation) const ONE_BYTE_VERSION: u64 = 1 + (1 + 2);

/// "" as "p\0": two leading scans, the prefix's retirement and two bytes
/// copied into four, and one empty component.
fn empty_canonical() -> CompilerUsage {
    bill(2 + (1 + 2) + (1 + 1), 4)
}

/// Admitting a spelling of a file the registry does not hold, with an empty
/// text, beside the spelling's canonical form of `file` bytes: the entry, the
/// file's fingerprint and lookup, two records with the file's copy, a fresh
/// bucket and the commit, with the first slots of the file's versions and
/// bucket, and of the file table and bucket map when they are `opened` here.
pub(in crate::db::operation) fn fresh_file(
    canonical: CompilerUsage,
    file: u64,
    opened: bool,
) -> CompilerUsage {
    canonical
        .checked_add(bill(
            1 + (file + 2) + 9 + 2 + file + FRESH_BUCKET_WORK + 1,
            2 * RECORD_STORAGE + file + 2 * FOUR_SLOTS + if opened { 2 * FOUR_SLOTS } else { 0 },
        ))
        .unwrap()
}

/// Admitting "" with an empty text into an empty registry.
pub(in crate::db::operation) fn empty_admission() -> CompilerUsage {
    fresh_file(empty_canonical(), "p\0".len() as u64, true)
}

/// Readmitting "" beside the walk over its versions: the entry, the canonical
/// form, the file's fingerprint, lookup, visit and two-byte comparison, the
/// receipt's record, and the commit.
pub(in crate::db::operation) fn known_empty_spelling(version_walk: u64) -> CompilerUsage {
    empty_canonical()
        .checked_add(bill(
            1 + 4 + (9 + 1 + (1 + 2 * 2)) + version_walk + 1 + 1,
            RECORD_STORAGE,
        ))
        .unwrap()
}

#[test]
fn empty_admission_has_an_exact_bill_and_stops_before_insertion() {
    let admission = empty_admission();
    let exact = request(admission.work, admission.storage);
    let admitted = exact.source_admission("", "").unwrap();
    assert_eq!(admitted.file.as_ref(), "p\0");
    assert_eq!(admitted.text.as_ref(), "");
    assert_eq!(exact.control.usage(), admission);
    exact.try_publish().unwrap();

    for (work, storage) in [
        (admission.work - 1, admission.storage),
        (admission.work, admission.storage - 1),
    ] {
        let stopped = request(work, storage);
        let error = stopped.source_admission("", "").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let state = stopped.source_registry().unwrap();
        assert_eq!(state.counts().0, 0);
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
    assert_eq!(sources.counts(), (0, 0));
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
    assert_eq!(sources.counts(), (1, 4));
    assert_eq!(sources.version_capacity(0), 4);
    drop(sources);
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        request.clone().source_admission("", "x"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.control.usage(), expected);
}

#[test]
fn canonical_spellings_share_one_file_and_its_versions() {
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
    let direct = bill(9 + 2 + (1 + 2) + 10 + 1 + folding(9) + file, 4 + 7);
    // "./empty.wzi" scans two more bytes, visits twelve offsets and skips its
    // "." component.
    let aliased = bill(
        11 + 2 + (1 + 2) + 12 + (1 + 1) + 1 + folding(9) + file,
        4 + 7,
    );
    // The second spelling finds the file and its empty version: the entry, the
    // file's fingerprint, lookup, visit and comparison, the version's visit and
    // comparison, the receipt's record, and the commit.
    let known = bill(
        1 + (file + 2) + (9 + 1 + (1 + 2 * file)) + (1 + 1) + 1 + 1,
        RECORD_STORAGE,
    );
    assert_eq!(
        request.control.usage(),
        fresh_file(direct, file, true)
            .checked_add(aliased)
            .and_then(|usage| usage.checked_add(known))
            .unwrap()
    );
    assert_eq!(request.source_registry().unwrap().counts(), (1, 4));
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
    assert_eq!(sources.counts(), (0, 0));
}

#[test]
fn retained_versions_and_files_grow_in_metered_steps_without_partial_membership() {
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
    assert_eq!(state.counts(), (1, 4));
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
    assert_eq!(state.counts(), (5, 8));
}

/// Admitting "aa" through "ee" with empty texts into one registry. Each
/// spelling becomes a four-byte file: two scanned bytes, two leading scans,
/// the prefix, three offsets, and the component's check, folding and two bytes
/// copied beside the prefix. The first admission opens the file table and the
/// bucket map, and the fifth moves both from four slots to eight.
pub(in crate::db::operation) fn five_files() -> CompilerUsage {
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
fn colliding_files_resolve_by_metered_byte_equality() {
    let (mut colliding, colliding_bill) = two_files::<BuildHasherDefault<Collision>>();
    let (plain, plain_bill) = two_files::<RandomState>();
    assert_eq!(colliding.counts(), (2, 4));
    assert_eq!(
        (colliding.file_buckets.len(), plain.file_buckets.len()),
        (1, 2)
    );
    // Colliding, the admission visits the other canonical file and compares it
    // up to its differing sixth byte; spread, it opens a bucket instead, a
    // retired shell and four slots.
    assert_eq!(colliding_bill.work, plain_bill.work + (1 + (1 + 2 * 6)) - 1);
    assert_eq!(colliding_bill.storage + FOUR_SLOTS, plain_bill.storage);

    // Readmitting a spelling finds its file by comparison: the entry; the
    // canonical form (eight scanned bytes, two leading scans, the prefix, nine
    // offsets, and the component's check, folding and ten bytes copied into
    // ten); the file's fingerprint and lookup, a visit and comparison per file
    // up to the match, the empty version's visit and comparison, the receipt's
    // record, and the commit.
    let canonical = 8 + 2 + (1 + 2) + 9 + 1 + folding(8) + 10;
    for (path, files) in [
        ("main.wzi", 1 + (1 + 2 * 10)),
        ("mail.wzi", (1 + (1 + 2 * 6)) + (1 + (1 + 2 * 10))),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let admitted = colliding.admit(&budget, path, "").unwrap();
        assert_eq!(admitted.file.as_ref(), format!("p\0{path}"));
        assert_eq!(
            budget.usage(),
            bill(
                1 + canonical + (10 + 2) + 9 + files + (1 + 1) + 1 + 1,
                (4 + 6) + RECORD_STORAGE,
            )
        );
    }
    assert_eq!(colliding.counts(), (2, 4));
}
