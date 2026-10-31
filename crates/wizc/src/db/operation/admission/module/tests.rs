use super::*;

use std::hash::BuildHasherDefault;

use crate::compiler_control::{CompilerControl, CompilerLimits, CompilerProfile, CompilerRequest};
use crate::db::intern::tests::Collision;
use crate::db::operation::source::tests::{
    FOUR_SLOTS, FRESH_BUCKET_WORK, ONE_BYTE_VERSION, RECORD_STORAGE, bill, copied, empty_admission,
    five_files, known_empty_spelling,
};

/// Finding the known file "p\0": its fingerprint, its bucket's lookup, and its
/// visit and comparison.
const KNOWN_EMPTY_FILE_WORK: u64 = (2 + 2) + (9 + 1 + (1 + 2 * 2));
/// An identity named "" with the requested origin: its visit, its name's
/// comparison and its origin.
const EMPTY_IDENTITY_WORK: u64 = 1 + 1 + 1;
/// A version spelled "" holding the same text: its visit, its spelling's
/// comparison and the text's identity.
const EMPTY_VERSION_WORK: u64 = 1 + 1 + 1;
/// An identity with a one-byte name that differs from the requested one-byte
/// name: its visit and the comparison up to that byte.
const ONE_BYTE_NAME_WORK: u64 = 1 + (1 + 2);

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

/// A module under a fresh file of `file` canonical bytes, named by `name` bytes
/// and spelled by `path` bytes: the entry, the file's fingerprint and lookup,
/// four records with the name's and spelling's copies, the file's fingerprint
/// again for its fresh bucket, and the commit, with the first slots of its
/// identity's versions, the file's identities and its bucket, and of the file
/// table and bucket map when they are `opened` here.
fn fresh_module(file: u64, name: u64, path: u64, opened: bool) -> CompilerUsage {
    CompilerUsage {
        work: 1 + (file + 2) + 9 + 4 + name + path + (file + 2) + FRESH_BUCKET_WORK + 1,
        storage: 4 * RECORD_STORAGE
            + name
            + path
            + 3 * FOUR_SLOTS
            + if opened { 2 * FOUR_SLOTS } else { 0 },
        modules: 1,
        ..CompilerUsage::default()
    }
}

/// A new identity under the known file "p\0": the entry, the file, the walk
/// over its identities, three records with the name's copy, the identity's
/// first version slots, and the commit.
fn new_identity(identity_walk: u64, name: u64) -> CompilerUsage {
    CompilerUsage {
        work: 1 + KNOWN_EMPTY_FILE_WORK + identity_walk + 3 + name + 1,
        storage: 3 * RECORD_STORAGE + name + FOUR_SLOTS,
        modules: 1,
        ..CompilerUsage::default()
    }
}

/// A new version of the known identity "" under "p\0": the entry, the file,
/// the identity, the walk over its versions, two records and the commit.
fn new_version(version_walk: u64) -> CompilerUsage {
    bill(
        1 + KNOWN_EMPTY_FILE_WORK + EMPTY_IDENTITY_WORK + version_walk + 2 + 1,
        2 * RECORD_STORAGE,
    )
}

fn empty_source(file: &str) -> AdmittedSource {
    AdmittedSource {
        file: Arc::from(file),
        text: Arc::from(""),
    }
}

/// A registry holding module `main` and then module `mail`, and the second admission's bill.
fn two_files<S: BuildHasher + Default>(
    main: &AdmittedSource,
    mail: &AdmittedSource,
) -> (ModuleRegistry<S>, CompilerUsage) {
    let mut modules = ModuleRegistry::<S>::default();
    let setup = CompilerControl::new(CompilerProfile::default());
    modules
        .admit(&setup, main.clone(), "main.wzi", "main", false)
        .unwrap();
    let budget = CompilerControl::new(CompilerProfile::default());
    modules
        .admit(&budget, mail.clone(), "mail.wzi", "mail", false)
        .unwrap();
    (modules, budget.usage())
}

#[test]
fn empty_module_admission_and_duplicate_have_independent_exact_bills() {
    // The empty source's admission, then its module under the fresh file.
    let first_usage = empty_admission()
        .checked_add(fresh_module(2, 0, 0, true))
        .unwrap();
    // The source again, then the entry, the file, the identity, the version
    // and the receipt's record.
    let duplicate_usage = known_empty_spelling(1 + 1)
        .checked_add(bill(
            1 + KNOWN_EMPTY_FILE_WORK + EMPTY_IDENTITY_WORK + EMPTY_VERSION_WORK + 1,
            RECORD_STORAGE,
        ))
        .unwrap();
    let total = first_usage.checked_add(duplicate_usage).unwrap();
    let exact = request(total.work, total.storage);
    let first = exact.module_admission("", "", "", false).unwrap();
    assert_eq!(exact.control().usage(), first_usage);
    let duplicate = exact.clone().module_admission("", "", "", false).unwrap();
    assert_eq!(first, duplicate);
    assert!(Arc::ptr_eq(&first.name, &duplicate.name));
    assert!(Arc::ptr_eq(&first.original_path, &duplicate.original_path));
    assert_eq!(exact.control().usage(), total);
    exact.try_publish().unwrap();

    let stopped_duplicate = request(total.work - 1, total.storage);
    stopped_duplicate
        .module_admission("", "", "", false)
        .unwrap();
    let error = stopped_duplicate
        .module_admission("", "", "", false)
        .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(stopped_duplicate.module_registry().unwrap().files(), 1);
    assert_eq!(stopped_duplicate.try_publish(), Err(error));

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
    let first_usage = empty_admission()
        .checked_add(fresh_module(2, 0, 0, true))
        .unwrap();
    // "x" is walked past on its length; "" matches its name and differs in
    // origin.
    for (name, origin, identity_walk) in [("x", false, 1 + 1), ("", true, EMPTY_IDENTITY_WORK)] {
        let request = generous();
        let first = request.module_admission("", "", "", false).unwrap();
        let second = request.module_admission("", "", name, origin).unwrap();
        assert_ne!(first, second);
        assert_eq!(first.source, second.source);
        let second_usage = known_empty_spelling(1 + 1)
            .checked_add(new_identity(identity_walk, name.len() as u64))
            .unwrap();
        assert_eq!(
            request.control().usage(),
            first_usage.checked_add(second_usage).unwrap()
        );
    }
    let request = generous();
    let first = request.module_admission("", "", "", false).unwrap();
    let changed = request.module_admission("", "x", "", false).unwrap();
    assert_ne!(first, changed);
    assert!(Arc::ptr_eq(&first.name, &changed.name));
    assert!(Arc::ptr_eq(&first.original_path, &changed.original_path));
    // The empty version is walked past on its length and "x" copied; the
    // module's version holds another text.
    let changed_usage = known_empty_spelling(1 + 1)
        .checked_add(copied(1))
        .and_then(|usage| usage.checked_add(new_version(EMPTY_VERSION_WORK)))
        .unwrap();
    assert_eq!(
        request.control().usage(),
        first_usage.checked_add(changed_usage).unwrap()
    );
}

#[test]
fn identity_and_version_capacities_grow_without_refund_or_partial_membership() {
    let exact = generous();
    for name in ["a", "b", "c", "d", "e"] {
        exact.module_admission("", "", name, false).unwrap();
    }
    // Each later one-byte name walks the identities before it, a visit and a
    // differing byte each; the fifth also moves four identities into eight slots.
    let mut expected = empty_admission()
        .checked_add(fresh_module(2, 1, 0, true))
        .unwrap();
    for known in 1..=4 {
        expected = expected
            .checked_add(known_empty_spelling(1 + 1))
            .and_then(|usage| usage.checked_add(new_identity(known * ONE_BYTE_NAME_WORK, 1)))
            .unwrap();
    }
    expected = expected.checked_add(bill(4, FOUR_SLOTS)).unwrap();
    assert_eq!(exact.control().usage(), expected);
    let (_, identities_capacity, versions) = exact.module_registry().unwrap().capacities(0);
    assert_eq!(identities_capacity, 8);
    assert_eq!(versions.len(), 5);

    let stopped = request(expected.work - 1, expected.storage);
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
    assert_eq!(stopped.control().usage().storage, expected.storage);

    let versions_request = generous();
    for text in ["a", "b", "c", "d", "e"] {
        versions_request
            .module_admission("", text, "", false)
            .unwrap();
    }
    // Each later one-byte text walks the source's versions before it, a visit
    // and a differing byte each, and the module's, a visit, spelling and text
    // identity each; the fifth moves four of each into eight slots.
    let mut expected = empty_admission()
        .checked_add(copied(1))
        .and_then(|usage| usage.checked_add(fresh_module(2, 0, 0, true)))
        .unwrap();
    for known in 1..=4 {
        expected = expected
            .checked_add(known_empty_spelling(known * ONE_BYTE_VERSION))
            .and_then(|usage| usage.checked_add(copied(1)))
            .and_then(|usage| usage.checked_add(new_version(known * EMPTY_VERSION_WORK)))
            .unwrap();
    }
    expected = expected.checked_add(bill(2 * 4, 2 * FOUR_SLOTS)).unwrap();
    assert_eq!(versions_request.control().usage(), expected);
    let (_, _, versions) = versions_request.module_registry().unwrap().capacities(0);
    assert_eq!(versions, vec![(5, 8)]);
}

#[test]
fn canonical_module_files_grow_in_metered_buckets() {
    let request = generous();
    for path in ["aa", "bb", "cc", "dd", "ee"] {
        request.module_admission(path, "", "", false).unwrap();
    }
    // Each module takes a fresh four-byte file spelled by two bytes; the first
    // opens the file table and bucket map, and the fifth moves both from four
    // slots into eight.
    let mut expected = five_files()
        .checked_add(bill(2 * 4, 2 * FOUR_SLOTS + 2 * FOUR_SLOTS))
        .unwrap();
    for _ in 0..5 {
        expected = expected.checked_add(fresh_module(4, 0, 2, false)).unwrap();
    }
    assert_eq!(request.control().usage(), expected);
    let state = request.module_registry().unwrap();
    assert_eq!(state.files(), 5);
    assert_eq!(state.capacities(0).0, 8);
}

#[test]
fn colliding_module_files_resolve_by_metered_byte_equality() {
    let main = empty_source("p\0main.wzi");
    let mail = empty_source("p\0mail.wzi");
    let (mut colliding, colliding_bill) = two_files::<BuildHasherDefault<Collision>>(&main, &mail);
    let (plain, plain_bill) = two_files::<RandomState>(&main, &mail);
    assert_eq!((colliding.files(), colliding.buckets.len()), (2, 1));
    assert_eq!((plain.files(), plain.buckets.len()), (2, 2));
    // Colliding, the admission visits the other canonical file and compares it
    // up to its sixth byte; spread, it opens a bucket instead, a retired shell
    // and four slots.
    assert_eq!(colliding_bill.work, plain_bill.work + (1 + (1 + 2 * 6)) - 1);
    assert_eq!(colliding_bill.storage + FOUR_SLOTS, plain_bill.storage);

    // Readmitting a module finds its file by comparison: the entry, the file's
    // fingerprint and lookup, a visit and comparison per file up to the match,
    // the identity's visit, four-byte name and origin, the version's visit,
    // eight-byte spelling and shared text, and the receipt's record.
    for (source, path, name, files) in [
        (&main, "main.wzi", "main", 1 + (1 + 2 * 10)),
        (
            &mail,
            "mail.wzi",
            "mail",
            (1 + (1 + 2 * 6)) + (1 + (1 + 2 * 10)),
        ),
    ] {
        let budget = CompilerControl::new(CompilerProfile::default());
        let admitted = colliding
            .admit(&budget, source.clone(), path, name, false)
            .unwrap();
        assert_eq!(
            (admitted.source.file.as_ref(), admitted.name.as_ref()),
            (source.file.as_ref(), name)
        );
        assert_eq!(
            budget.usage(),
            bill(
                1 + (10 + 2) + 9 + files + (1 + (1 + 2 * 4) + 1) + (1 + (1 + 2 * 8) + 1) + 1,
                RECORD_STORAGE,
            )
        );
    }
    assert_eq!(colliding.capacities(1).2, vec![(1, 4)]);
}
