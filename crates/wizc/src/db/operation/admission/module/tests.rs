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

fn generous() -> CompilerRequest {
    request(1_000_000, 1_000_000)
}

fn measured() -> (CompilerUsage, CompilerUsage, CompilerUsage) {
    let request = generous();
    request.module_admission("", "", "", false).unwrap();
    let first = request.control().usage();
    request.clone().module_admission("", "", "", false).unwrap();
    let duplicate = request.control().usage().checked_sub(first).unwrap();
    request.admitted_module("", "", "", false).unwrap();
    let guard = request
        .control()
        .usage()
        .checked_sub(first)
        .unwrap()
        .checked_sub(duplicate)
        .unwrap();
    (first, duplicate, guard)
}

#[test]
fn empty_module_admission_and_duplicate_have_independent_exact_bills() {
    let (first_usage, duplicate_usage, guard_usage) = measured();
    assert_eq!(first_usage.modules, 1);
    assert_eq!(duplicate_usage.modules, 0);
    assert_eq!(guard_usage.storage, 0);
    let total = first_usage
        .checked_add(duplicate_usage)
        .unwrap()
        .checked_add(guard_usage)
        .unwrap();
    let exact = request(total.work, total.storage);
    let first = exact.module_admission("", "", "", false).unwrap();
    assert_eq!(exact.control().usage(), first_usage);
    let duplicate = exact.clone().module_admission("", "", "", false).unwrap();
    assert_eq!(first, duplicate);
    assert!(Arc::ptr_eq(&first.name, &duplicate.name));
    assert!(Arc::ptr_eq(&first.original_path, &duplicate.original_path));
    assert_eq!(exact.admitted_module("", "", "", false).unwrap(), first);
    assert_eq!(exact.control().usage(), total);
    exact.try_publish().unwrap();

    let stopped_guard = request(first_usage.work + guard_usage.work - 1, first_usage.storage);
    stopped_guard.module_admission("", "", "", false).unwrap();
    let error = stopped_guard
        .admitted_module("", "", "", false)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(stopped_guard.module_registry().unwrap().files(), 1);
    assert_eq!(stopped_guard.try_publish(), Err(error));

    for (work, storage) in [
        (first_usage.work - 1, first_usage.storage),
        (first_usage.work, first_usage.storage - 1),
    ] {
        let stopped = request(work, storage);
        let error = stopped.module_admission("", "", "", false).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(stopped.module_registry().unwrap().files(), 0);
        assert_eq!(stopped.try_publish(), Err(error));
        let fresh = request(first_usage.work, first_usage.storage);
        fresh.module_admission("", "", "", false).unwrap();
    }
}

#[test]
fn names_origins_and_source_versions_preserve_distinct_cardinality() {
    for (name, origin) in [("x", false), ("", true)] {
        let request = generous();
        let first = request.module_admission("", "", "", false).unwrap();
        let second = request.module_admission("", "", name, origin).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.source, second.source);
        assert_eq!(request.control().usage().modules, 2);
        assert_eq!(request.control().usage().operation_source_bytes, 0);
    }
    let request = generous();
    let first = request.module_admission("", "", "", false).unwrap();
    let changed = request.module_admission("", "x", "", false).unwrap();
    assert_ne!(first, changed);
    assert!(Arc::ptr_eq(&first.name, &changed.name));
    assert!(Arc::ptr_eq(&first.original_path, &changed.original_path));
    assert_eq!(request.control().usage().modules, 1);
    assert_eq!(request.control().usage().operation_source_bytes, 1);
}

#[test]
fn guard_uses_metered_source_value_identity_across_distinct_arcs() {
    let request = generous();
    let first = request.module_admission("", "x", "", false).unwrap();
    let source = AdmittedSource {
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
    assert!(Arc::ptr_eq(&guarded.source.text, &first.source.text));
    let bill = request.control().usage().checked_sub(before).unwrap();
    assert_eq!(bill.storage, 0);
    assert_eq!(
        bill.work,
        ("p\0".len() as u64 + 2) + 9 + 1 + 5 + 1 + 1 + 1 + 1 + 1 + 3
    );
}

#[test]
fn identity_and_version_capacities_grow_without_refund_or_partial_membership() {
    let exact = generous();
    for name in ["a", "b", "c", "d", "e"] {
        exact.module_admission("", "", name, false).unwrap();
    }
    let measured = exact.control().usage();
    assert_eq!(measured.modules, 5);
    let (_, identities_capacity, versions) = exact.module_registry().unwrap().capacities(0);
    assert_eq!(identities_capacity, 8);
    assert_eq!(versions.len(), 5);

    let stopped = request(measured.work - 1, measured.storage);
    for name in ["a", "b", "c", "d"] {
        stopped.module_admission("", "", name, false).unwrap();
    }
    assert!(matches!(
        stopped.module_admission("", "", "e", false),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let (_, identities_capacity, versions) = stopped.module_registry().unwrap().capacities(0);
    assert_eq!(identities_capacity, 8);
    assert_eq!(versions.len(), 4);
    assert_eq!(stopped.control().usage().storage, measured.storage);

    let versions_request = generous();
    for text in ["a", "b", "c", "d", "e"] {
        versions_request
            .module_admission("", text, "", false)
            .unwrap();
    }
    assert_eq!(versions_request.control().usage().modules, 1);
    assert_eq!(versions_request.control().usage().operation_source_bytes, 5);
    let (_, _, versions) = versions_request.module_registry().unwrap().capacities(0);
    assert_eq!(versions, vec![(5, 8)]);
}

#[test]
fn canonical_module_files_grow_in_metered_buckets() {
    let request = generous();
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        request.module_admission(path, "", "", false).unwrap();
    }
    assert_eq!(request.control().usage().modules, 5);
    let state = request.module_registry().unwrap();
    assert_eq!(state.files(), 5);
    assert_eq!(state.capacities(0).0, 8);
}
