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

fn measured_admission() -> (CompilerUsage, CompilerUsage) {
    let request = Request::new(CompilerProfile::default());
    request.source_admission("", "").unwrap();
    let admission = request.control.usage();
    request.admitted_source("", "").unwrap();
    (
        admission,
        request.control.usage().checked_sub(admission).unwrap(),
    )
}

#[test]
fn empty_admission_has_an_independent_exact_bill_and_stops_before_insertion() {
    let (admission, guard) = measured_admission();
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
    let first_usage = request.control.usage();
    assert_eq!(first_usage.operation_source_bytes, 1);
    let repeated = request.clone().source_admission("", "x").unwrap();
    assert!(Arc::ptr_eq(&first.text, &repeated.text));
    let repeated_usage = request.control.usage();
    assert_eq!(repeated_usage.operation_source_bytes, 1);
    assert!(repeated_usage.storage > first_usage.storage);
    let changed = request.source_admission("", "y").unwrap();
    assert!(Arc::ptr_eq(&first.file, &changed.file));
    assert!(!Arc::ptr_eq(&first.text, &changed.text));
    let changed_usage = request.control.usage();
    assert_eq!(changed_usage.operation_source_bytes, 2);
    assert!(changed_usage.storage > repeated_usage.storage);
    let sources = request.source_registry().unwrap();
    assert_eq!(sources.counts(), (1, 1, 4, 4));
    assert_eq!(sources.version_capacity(0), 4);
    drop(sources);
    let before = request.control.usage();
    assert_eq!(request.admitted_source("", "x").unwrap(), first);
    let first_guard = request.control.usage().checked_sub(before).unwrap();
    let before = request.control.usage();
    assert_eq!(request.admitted_source("", "y").unwrap(), changed);
    let second_guard = request.control.usage().checked_sub(before).unwrap();
    assert_eq!(first_guard.storage, 0);
    assert_eq!(second_guard.work - first_guard.work, 4);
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
    assert_eq!(request.control.usage().operation_source_bytes, 0);
    assert_eq!(request.source_registry().unwrap().counts(), (1, 2, 4, 4));
    let before = request.control.usage();
    assert_eq!(request.admitted_source("empty.wzi", "").unwrap(), first);
    let direct = request.control.usage().checked_sub(before).unwrap();
    let before = request.control.usage();
    assert_eq!(request.admitted_source("./empty.wzi", "").unwrap(), first);
    let aliased = request.control.usage().checked_sub(before).unwrap();
    assert_eq!(aliased.work - direct.work, 2 + 2 * 2);
    let before = request.control.usage();
    assert_eq!(
        request.admitted_source("././empty.wzi", ""),
        Err(CompilerError::Invalidated)
    );
    let refused = request.control.usage().checked_sub(before).unwrap();
    assert!(refused.work < aliased.work);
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
    let measured = versions.control.usage();
    assert_eq!(measured.operation_source_bytes, 5);
    let state = versions.source_registry().unwrap();
    assert_eq!(state.counts(), (1, 1, 4, 4));
    assert_eq!(state.version_capacity(0), 8);
    drop(state);

    let stopped = request(measured.work - 1, measured.storage);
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
    assert_eq!(stopped.control.usage().storage, measured.storage);
    drop(state);

    let files = Request::new(CompilerProfile::default());
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        files.source_admission(path, "").unwrap();
    }
    let state = files.source_registry().unwrap();
    assert_eq!(state.counts(), (5, 5, 8, 8));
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
