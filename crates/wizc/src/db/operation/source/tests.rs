use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile};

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

#[test]
fn empty_admission_has_an_independent_exact_bill_and_stops_before_insertion() {
    let exact = request(30, 398);
    let key = exact.source_key("", "").unwrap();
    assert_eq!(key.file.as_ref(), "p\0");
    assert_eq!(key.text.as_ref(), "");
    assert_eq!(
        exact.control.usage(),
        CompilerUsage {
            work: 24,
            storage: 398,
            ..CompilerUsage::default()
        }
    );
    let before = exact.control.usage();
    let guarded = exact.source_key_guard("", "").unwrap();
    assert!(Arc::ptr_eq(&key.file, &guarded.file));
    assert!(Arc::ptr_eq(&key.text, &guarded.text));
    assert_eq!(
        exact.control.usage(),
        CompilerUsage {
            work: 30,
            storage: 398,
            ..CompilerUsage::default()
        }
    );
    exact.try_publish().unwrap();

    let stopped_guard = request(29, 398);
    stopped_guard.source_key("", "").unwrap();
    let error = stopped_guard.source_key_guard("", "").unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    let state = stopped_guard.source_registry().unwrap();
    assert_eq!(state.files.len(), 1);
    assert_eq!(state.aliases.len(), 1);
    drop(state);
    assert_eq!(stopped_guard.try_publish(), Err(error));

    for (work, storage) in [(23, 398), (24, 397)] {
        let stopped = request(work, storage);
        let error = stopped.source_key("", "").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let state = stopped.source_registry().unwrap();
        assert!(state.files.is_empty());
        assert!(state.aliases.is_empty());
        assert_eq!((state.file_capacity, state.alias_capacity), (4, 4));
        drop(state);
        assert_eq!(stopped.try_publish(), Err(error));
        let next = request(24, 398);
        next.source_key("", "").unwrap();
        assert_eq!(next.control.usage(), before);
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
        request.source_key("main.wzi", ""),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(observed.load(Ordering::SeqCst));
    let sources = request.source_registry().unwrap();
    assert!(sources.files.is_empty());
    assert!(sources.aliases.is_empty());
}

#[test]
fn reentrant_and_concurrent_source_registry_leases_invalidate_the_request() {
    use std::sync::mpsc;
    use std::time::Duration;

    let reentrant = Request::new(CompilerProfile::default());
    let lease = reentrant.source_registry().unwrap();
    assert_eq!(
        reentrant.source_key("main.wzi", "").unwrap_err(),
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
        concurrent.source_key("main.wzi", "").unwrap_err(),
        CompilerError::Invalidated
    );
    release_tx.send(()).unwrap();
    worker.join().unwrap();
    assert_eq!(concurrent.poll(), Err(CompilerError::Invalidated));
}

#[test]
fn repeated_admission_and_versions_share_request_storage_without_refunding() {
    let request = Request::new(CompilerProfile::default());
    let first = request.source_key("", "x").unwrap();
    assert_eq!(
        request.control.usage(),
        CompilerUsage {
            work: 25,
            storage: 399,
            operation_source_bytes: 1,
            ..CompilerUsage::default()
        }
    );
    let repeated = request.clone().source_key("", "x").unwrap();
    assert!(Arc::ptr_eq(&first.text, &repeated.text));
    assert_eq!(
        request.control.usage(),
        CompilerUsage {
            work: 43,
            storage: 483,
            operation_source_bytes: 1,
            ..CompilerUsage::default()
        }
    );
    let changed = request.source_key("", "y").unwrap();
    assert!(Arc::ptr_eq(&first.file, &changed.file));
    assert!(!Arc::ptr_eq(&first.text, &changed.text));
    assert_eq!(
        request.control.usage(),
        CompilerUsage {
            work: 69,
            storage: 568,
            operation_source_bytes: 2,
            ..CompilerUsage::default()
        }
    );
    let sources = request.source_registry().unwrap();
    assert_eq!(sources.files.len(), 1);
    assert_eq!(sources.aliases.len(), 1);
    assert_eq!(sources.files.values().next().unwrap().capacity, 4);
    drop(sources);
    let before = request.control.usage();
    assert_eq!(request.source_key_guard("", "x").unwrap(), first);
    assert_eq!(request.control.usage().work - before.work, 8);
    let before = request.control.usage();
    assert_eq!(request.source_key_guard("", "y").unwrap(), changed);
    assert_eq!(request.control.usage().work - before.work, 12);
    let before = request.control.usage();
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        request.clone().source_key_guard("", "x"),
        Err(CompilerError::Cancelled)
    );
    assert_eq!(request.control.usage(), before);
}

#[test]
fn canonical_aliases_retain_exact_spelling_guards_and_fresh_inputs_require_admission() {
    let request = Request::new(CompilerProfile::default());
    let first = request.source_key("empty.wzi", "").unwrap();
    let alias = request.source_key("./empty.wzi", "").unwrap();
    assert_eq!(first, alias);
    assert!(Arc::ptr_eq(&first.file, &alias.file));
    assert!(Arc::ptr_eq(&first.text, &alias.text));
    assert_eq!(
        request.control.usage().work,
        202 + if cfg!(windows) { 18 } else { 0 }
    );
    assert_eq!(request.control.usage().storage, 605);
    let before = request.control.usage();
    assert_eq!(request.source_key_guard("empty.wzi", "").unwrap(), first);
    assert_eq!(request.control.usage().work - before.work, 24);
    let before = request.control.usage();
    assert_eq!(request.source_key_guard("./empty.wzi", "").unwrap(), first);
    assert_eq!(request.control.usage().work - before.work, 26);
    let before = request.control.usage();
    assert_eq!(
        request.source_key_guard("././empty.wzi", ""),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(request.control.usage().work - before.work, 14);
    let fresh = Request::new(CompilerProfile::default());
    assert_eq!(
        fresh.source_key_guard("empty.wzi", ""),
        Err(CompilerError::Invalidated)
    );
    assert_eq!(
        fresh.control.usage(),
        CompilerUsage {
            work: 10,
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
        request.source_key("ordinary.wzi", "\u{e9}"),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(request.control.usage(), CompilerUsage::default());
    let sources = request.source_registry().unwrap();
    assert!(sources.files.is_empty());
    assert!(sources.aliases.is_empty());
    assert_eq!((sources.file_capacity, sources.alias_capacity), (0, 0));
}

#[test]
fn retained_version_and_map_growth_bill_relocation_and_complete_key_rehashing() {
    let versions = request(157, 771);
    for text in ["a", "b", "c", "d", "e"] {
        versions.source_key("", text).unwrap();
    }
    assert_eq!(
        versions.control.usage(),
        CompilerUsage {
            work: 157,
            storage: 771,
            operation_source_bytes: 5,
            ..CompilerUsage::default()
        }
    );
    let state = versions.source_registry().unwrap();
    assert_eq!(state.files.values().next().unwrap().capacity, 8);
    drop(state);

    let stopped = request(156, 771);
    for text in ["a", "b", "c", "d"] {
        stopped.source_key("", text).unwrap();
    }
    assert!(matches!(
        stopped.source_key("", "e"),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let state = stopped.source_registry().unwrap();
    let versions = state.files.values().next().unwrap();
    assert_eq!(versions.values.len(), 4);
    assert_eq!(versions.capacity, 8);
    assert_eq!(stopped.control.usage().storage, 771);
    drop(state);

    let work = 250 + if cfg!(windows) { 10 } else { 0 };
    let files = request(work, 1818);
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        files.source_key(path, "").unwrap();
    }
    assert_eq!(
        files.control.usage(),
        CompilerUsage {
            work,
            storage: 1818,
            ..CompilerUsage::default()
        }
    );
    let state = files.source_registry().unwrap();
    assert_eq!((state.files.len(), state.aliases.len()), (5, 5));
    assert_eq!((state.file_capacity, state.alias_capacity), (8, 8));
    assert_eq!((state.file_hash_work, state.alias_hash_work), (25, 15));
}
