use super::*;
use crate::compiler_control::{CompilerLimits, CompilerRequest};

fn request(work: u64, storage: u64) -> CompilerRequest {
    CompilerRequest::new(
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
fn empty_module_admission_and_duplicate_have_independent_exact_bills() {
    let exact = request(81, 1106);
    let first = exact.module_key("", "", "", false).unwrap();
    assert_eq!(
        exact.control().usage(),
        CompilerUsage {
            work: 39,
            storage: 942,
            modules: 1,
            ..CompilerUsage::default()
        }
    );
    let duplicate = exact.clone().module_key("", "", "", false).unwrap();
    assert_eq!(first, duplicate);
    assert!(Arc::ptr_eq(&first.name, &duplicate.name));
    assert!(Arc::ptr_eq(&first.original_path, &duplicate.original_path));
    assert_eq!(
        exact.control().usage(),
        CompilerUsage {
            work: 66,
            storage: 1106,
            modules: 1,
            ..CompilerUsage::default()
        }
    );
    let before = exact.control().usage();
    assert_eq!(exact.module_key_guard("", "", "", false).unwrap(), first);
    assert_eq!(exact.control().usage().work - before.work, 15);
    assert_eq!(exact.control().usage().storage, before.storage);
    exact.try_publish().unwrap();

    let stopped_guard = request(53, 942);
    stopped_guard.module_key("", "", "", false).unwrap();
    let error = stopped_guard
        .module_key_guard("", "", "", false)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(stopped_guard.module_registry().unwrap().files.len(), 1);
    assert_eq!(stopped_guard.try_publish(), Err(error));

    for (work, storage) in [(38, 942), (39, 941)] {
        let stopped = request(work, storage);
        let error = stopped.module_key("", "", "", false).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(stopped.module_registry().unwrap().files.is_empty());
        assert_eq!(stopped.try_publish(), Err(error));
        let fresh = request(39, 942);
        fresh.module_key("", "", "", false).unwrap();
    }
}

#[test]
fn names_origins_and_source_versions_preserve_distinct_cardinality_and_exact_keys() {
    for (name, origin, storage) in [("x", false, 429), ("", true, 428)] {
        let request = request(74, 942 + storage);
        let first = request.module_key("", "", "", false).unwrap();
        let second = request.module_key("", "", name, origin).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.source, second.source);
        assert_eq!(
            request.control().usage(),
            CompilerUsage {
                work: 74,
                storage: 942 + storage,
                modules: 2,
                ..CompilerUsage::default()
            }
        );
    }
    let request = request(83, 1267);
    let first = request.module_key("", "", "", false).unwrap();
    let changed = request.module_key("", "x", "", false).unwrap();
    assert_ne!(first, changed);
    assert!(Arc::ptr_eq(&first.name, &changed.name));
    assert!(Arc::ptr_eq(&first.original_path, &changed.original_path));
    assert_eq!(
        request.control().usage(),
        CompilerUsage {
            work: 83,
            storage: 1267,
            modules: 1,
            operation_source_bytes: 1,
            ..CompilerUsage::default()
        }
    );
}

#[test]
fn guard_uses_metered_source_value_identity_across_distinct_arcs() {
    let request = request(100, 2_000);
    let first = request.module_key("", "x", "", false).unwrap();
    let source = SourceKey {
        file: Arc::from(first.source.file.as_ref()),
        text: Arc::from(first.source.text.as_ref()),
    };
    assert!(!Arc::ptr_eq(&first.source.text, &source.text));
    let before = request.control().usage();
    let guarded = request
        .module_registry()
        .unwrap()
        .guard(request.control(), source, "", "", false)
        .unwrap();
    assert_eq!(guarded, first);
    assert_eq!(request.control().usage().work - before.work, 11);
    assert_eq!(request.control().usage().storage, before.storage);
}

#[test]
fn identity_and_version_capacities_grow_without_refund_or_partial_membership() {
    let exact = request(216, 2691);
    for name in ["a", "b", "c", "d", "e"] {
        exact.module_key("", "", name, false).unwrap();
    }
    assert_eq!(
        exact.control().usage(),
        CompilerUsage {
            work: 216,
            storage: 2691,
            modules: 5,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        exact
            .module_registry()
            .unwrap()
            .files
            .values()
            .next()
            .unwrap()
            .capacity,
        8
    );

    let stopped = request(215, 2691);
    for name in ["a", "b", "c", "d"] {
        stopped.module_key("", "", name, false).unwrap();
    }
    assert!(matches!(
        stopped.module_key("", "", "e", false),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let state = stopped.module_registry().unwrap();
    let identities = state.files.values().next().unwrap();
    assert_eq!(identities.values.len(), 4);
    assert_eq!(identities.capacity, 8);
    assert_eq!(stopped.control().usage().storage, 2691);
    drop(state);

    let versions = request(274, 2307);
    for text in ["a", "b", "c", "d", "e"] {
        versions.module_key("", text, "", false).unwrap();
    }
    assert_eq!(
        versions.control().usage(),
        CompilerUsage {
            work: 274,
            storage: 2307,
            modules: 1,
            operation_source_bytes: 5,
            ..CompilerUsage::default()
        }
    );
    assert_eq!(
        versions
            .module_registry()
            .unwrap()
            .files
            .values()
            .next()
            .unwrap()
            .values[0]
            .capacity,
        8
    );
}

#[test]
fn canonical_module_file_growth_charges_all_retained_key_hashes() {
    let work = 379 + if cfg!(windows) { 10 } else { 0 };
    let request = request(work, 4452);
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        request.module_key(path, "", "", false).unwrap();
    }
    assert_eq!(
        request.control().usage(),
        CompilerUsage {
            work,
            storage: 4452,
            modules: 5,
            ..CompilerUsage::default()
        }
    );
    let state = request.module_registry().unwrap();
    assert_eq!(state.files.len(), 5);
    assert_eq!(state.capacity, 8);
    assert_eq!(state.hash_work, 25);
}
