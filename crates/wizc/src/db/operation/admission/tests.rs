use std::sync::Arc;

use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::Database;
use crate::db::operation::source::AdmittedSource;
use crate::db::operation::source::tests::{
    FOUR_SLOTS, FRESH_BUCKET_WORK, RECORD_STORAGE, bill, folding, fresh_file,
};

fn request(modules: u64, program_targets: u64) -> Request {
    Request::new(
        CompilerLimits {
            modules,
            program_targets,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn module_admission_uses_canonical_file_name_and_prelude_status() {
    let request = request(3, 0);
    let first = request
        .module_admission("pkg/a.wzi", "x", "a", false)
        .unwrap();
    let alias = request
        .module_admission("pkg/./a.wzi", "x", "a", false)
        .unwrap();
    let changed = request
        .module_admission("pkg/a.wzi", "y", "a", false)
        .unwrap();
    assert_ne!(first, alias);
    assert_ne!(first, changed);
    assert_eq!(first.source, alias.source);
    assert_eq!(request.control.usage().modules, 1);
    assert_eq!(request.control.usage().operation_source_bytes, 2);
    request
        .module_admission("pkg/a.wzi", "x", "renamed", false)
        .unwrap();
    request
        .module_admission("pkg/a.wzi", "x", "a", true)
        .unwrap();
    assert_eq!(request.control.usage().modules, 3);
    assert_eq!(request.control.usage().operation_source_bytes, 2);
    assert!(matches!(
        request.module_admission("pkg/b.wzi", "", "b", false),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        request.poll(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn retained_module_admissions_share_metadata_without_skipping_stops() {
    let request = request(1, 0);
    let first = request.module_admission("a.wzi", "x", "a", false).unwrap();
    let repeated = request
        .clone()
        .module_admission("a.wzi", "x", "a", false)
        .unwrap();
    assert!(Arc::ptr_eq(&first.name, &repeated.name));
    assert!(Arc::ptr_eq(&first.original_path, &repeated.original_path));
    assert!(Arc::ptr_eq(&first.source.text, &repeated.source.text));
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        request.module_admission("a.wzi", "x", "a", false),
        Err(CompilerError::Cancelled)
    );
    let fresh = Request::new(CompilerProfile::default());
    fresh.module_admission("a.wzi", "x", "a", false).unwrap();
    assert_eq!(fresh.control.usage().modules, 1);
}

#[test]
fn module_admission_charges_and_stops_with_the_registry_mutex_unlocked() {
    use crate::db::arena::tests::{Fault, ProbeBudget};

    for work in [0, CompilerLimits::V1.work] {
        let request = Request::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let watched = Arc::clone(&request.modules);
        let budget = ProbeBudget::new(request.control.clone(), Fault::None)
            .watching(move || watched.try_lock().is_ok());
        let source = AdmittedSource {
            file: Arc::from("p\0"),
            text: Arc::from(""),
        };
        let mut registry = request.module_registry().unwrap();
        let result = registry.admit(&budget, source, "", "", false);
        match work {
            0 => assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. }))),
            _ => assert!(result.is_ok()),
        }
        assert!(budget.watched.get() > 0);
        assert_eq!(budget.held.get(), 0);
    }
}

#[test]
fn target_admission_charges_and_stops_with_the_registry_mutex_unlocked() {
    use crate::db::arena::tests::{Fault, ProbeBudget};

    for work in [0, CompilerLimits::V1.work] {
        let request = Request::new(
            CompilerLimits {
                work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let watched = Arc::clone(&request.targets);
        let budget = ProbeBudget::new(request.control.clone(), Fault::None)
            .watching(move || watched.try_lock().is_ok());
        let key = target::AdmittedProgram {
            modules: Arc::from([]),
            entry: 0,
            implicit_prelude: None,
        };
        let mut registry = request.target_registry().unwrap();
        let result = registry.admit(&budget, key);
        match work {
            0 => assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. }))),
            _ => assert!(result.is_ok()),
        }
        assert!(budget.watched.get() > 0);
        assert_eq!(budget.held.get(), 0);
    }
}

#[test]
fn module_and_target_registry_leases_are_independent() {
    let request = Request::new(CompilerProfile::default());
    let source = AdmittedSource {
        file: Arc::from("p\0"),
        text: Arc::from(""),
    };
    let mut modules = request.module_registry().unwrap();
    let module = modules
        .admit(request.control(), source, "main.wzi", "main", false)
        .unwrap();
    let mut targets = request.target_registry().unwrap();
    let target = targets
        .admit(
            request.control(),
            target::AdmittedProgram {
                modules: Arc::from([module.clone()]),
                entry: 0,
                implicit_prelude: None,
            },
        )
        .unwrap();
    drop(modules);

    let readmitted = request
        .module_registry()
        .unwrap()
        .admit(
            request.control(),
            module.source.clone(),
            "main.wzi",
            "main",
            false,
        )
        .unwrap();
    drop(targets);
    assert_eq!(readmitted, module);
    assert_eq!(target.modules.as_ref(), [module]);
}

#[test]
fn reentrant_admission_registry_leases_invalidate_the_request() {
    for target in [false, true] {
        let request = Request::new(CompilerProfile::default());
        if target {
            let lease = request.target_registry().unwrap();
            assert_eq!(
                request.target_registry().err(),
                Some(CompilerError::Invalidated)
            );
            drop(lease);
        } else {
            let lease = request.module_registry().unwrap();
            assert_eq!(
                request.module_registry().err(),
                Some(CompilerError::Invalidated)
            );
            drop(lease);
        }
        assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    }
}

#[test]
fn concurrent_admission_registry_leases_invalidate_the_request() {
    use std::sync::mpsc;
    use std::time::Duration;

    for target in [false, true] {
        let request = Request::new(CompilerProfile::default());
        let shared = request.clone();
        let (entered_tx, entered_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        let worker = std::thread::spawn(move || {
            if target {
                let lease = shared.target_registry().unwrap();
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                drop(lease);
            } else {
                let lease = shared.module_registry().unwrap();
                entered_tx.send(()).unwrap();
                release_rx.recv_timeout(Duration::from_secs(10)).unwrap();
                drop(lease);
            }
        });
        entered_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        let error = if target {
            request.target_registry().err()
        } else {
            request.module_registry().err()
        };
        assert_eq!(error, Some(CompilerError::Invalidated));
        release_tx.send(()).unwrap();
        worker.join().unwrap();
        assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    }
}

fn module(owner: &Request, db: &Database, name: &str) -> ModuleFile {
    ModuleFile::new(owner, db, &format!("{name}.wzi"), "", name).unwrap()
}

fn program(owner: &Request, db: &Database, files: &[ModuleFile], entry: usize) -> Program {
    Program::new(owner, db, files, entry).unwrap()
}

#[test]
fn target_identity_keeps_order_multiplicity_entry_and_prelude() {
    let db = Database::default();
    let owner = Request::new(CompilerProfile::default());
    let a = module(&owner, &db, "a");
    let b = module(&owner, &db, "b");
    let prelude = ModuleFile::prelude(&owner, &db).unwrap();
    let request = request(3, 6);
    let admit = |files: &[ModuleFile], entry| {
        request
            .admit_program_inputs(&db, program(&owner, &db, files, entry))
            .map(|_| request.control.usage().program_targets)
    };
    assert_eq!(admit(&[a, b], 0), Ok(1));
    let other = Request::new(CompilerProfile::default());
    let equal = [module(&other, &db, "a"), module(&other, &db, "b")];
    assert_eq!(equal, [a, b]);
    assert_eq!(admit(&equal, 0), Ok(1));
    for (expected, (files, entry)) in (2..).zip([
        (&[b, a][..], 0),
        (&[a, b], 1),
        (&[a, a, b], 0),
        (&[a, b, prelude], 0),
        (&[a, b], usize::MAX),
    ]) {
        assert_eq!(admit(files, entry), Ok(expected));
    }
    assert_eq!(request.control.usage().modules, 3);
    drop(other);
    let counts = || {
        let counts = db.arena_store().counts();
        (
            counts.programs,
            counts.modules,
            counts.sources,
            counts.roots,
        )
    };
    assert_eq!(counts(), (6, 3, 3, 2));
    assert!(matches!(
        admit(&[a], 0),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    drop(request);
    assert_eq!(counts(), (7, 3, 3, 1));
    drop(owner);
    assert_eq!(counts(), (0, 0, 0, 0));
}

/// Hashing a module into a target's fingerprint: the length and bytes of each
/// of its four texts, and its origin.
fn hashed(module: &AdmittedModule) -> u64 {
    [
        &module.name,
        &module.original_path,
        &module.source.file,
        &module.source.text,
    ]
    .iter()
    .map(|text| 1 + text.len() as u64)
    .sum::<u64>()
        + 1
}

#[test]
fn zero_cardinality_limits_refuse_before_analysis_and_before_any_root() {
    use crate::db::input::PRELUDE_SOURCE;
    use crate::project::PRELUDE;

    let db = Database::default();
    let owner = Request::new(CompilerProfile::default());
    let a = module(&owner, &db, "a");
    let program = program(&owner, &db, &[a], 0);
    let stored = db.arena_store().counts();
    // The program's record, its one module in its list's first four slots,
    // and a module's record and four texts.
    let program_resolution = bill(1 + 1, FOUR_SLOTS);
    let module_resolution = bill(5, 0);
    // The implicit prelude goes first, billed as admitting it alone bills it.
    let prelude_alone = |modules| {
        let alone = request(modules, 1);
        let admitted = alone.module_admission(PRELUDE, PRELUDE_SOURCE, PRELUDE, true);
        (admitted, alone.control.usage())
    };
    let (_, mut prelude_refused) = prelude_alone(0);
    prelude_refused.work -= PRELUDE_SOURCE.len() as u64;
    prelude_refused.storage -= PRELUDE_SOURCE.len() as u64;
    let immutable_first = bill(
        18 + 2,
        FOUR_SLOTS + (64 + 4 * LOGICAL_SLOT_BYTES) + (64 + 2 * LOGICAL_SLOT_BYTES),
    );
    let started = [module_resolution, prelude_refused, immutable_first]
        .into_iter()
        .try_fold(program_resolution, CompilerUsage::checked_add)
        .unwrap();

    let modules = request(0, 1);
    assert!(matches!(
        modules.admit_program_inputs(&db, program),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(modules.control.usage(), started);

    let (prelude, mut prelude_admission) = prelude_alone(1);
    prelude_admission.work -= PRELUDE_SOURCE.len() as u64;
    prelude_admission.storage -= PRELUDE_SOURCE.len() as u64;
    let prelude = prelude.unwrap();
    let file = "p\0a.wzi".len() as u64;
    // "a.wzi" as "p\0a.wzi": five scanned bytes, two leading scans, the prefix,
    // six offsets, and the component's check, folding and seven bytes copied
    // into eight.
    let canonical = bill(5 + 2 + (1 + 2) + 6 + 1 + folding(5) + file, 8);
    // The target's first record and its loop's first visit.
    let target_start = bill(1 + 1, 64);
    // The module's entry, and its file's fingerprint and lookup.
    let module_lookup = bill(1 + (file + 2) + 9, 0);
    // The rest of the module: four records with the name's and the spelling's
    // copies, the file's fingerprint again, a fresh bucket and the commit, with
    // the first slots of its versions, identities and bucket. The prelude
    // opened the file table and the bucket map of both registries.
    let module_rest = CompilerUsage {
        work: 4 + 1 + 5 + (file + 2) + FRESH_BUCKET_WORK + 1,
        storage: 4 * RECORD_STORAGE + 1 + 5 + 3 * FOUR_SLOTS,
        modules: 1,
        ..CompilerUsage::default()
    };
    // The rest of the target: its ordered slots and the push, the loop's
    // closing visit, a record of one slot and its counts.
    let target_rest = bill(
        1 + 1 + 1 + (1 + 1),
        FOUR_SLOTS + (64 + LOGICAL_SLOT_BYTES) + LOGICAL_SLOT_BYTES,
    );
    let admitted_a = AdmittedModule {
        name: Arc::from("a"),
        original_path: Arc::from("a.wzi"),
        source: AdmittedSource {
            file: Arc::from("p\0a.wzi"),
            text: Arc::from(""),
        },
        is_standard: false,
    };
    // The target's fingerprint (its length and entry, the module's visit and
    // hashing, the implicit prelude's tag and hashing) and lookup, before its
    // cardinality refuses it.
    let target_lookup = bill(
        2 + (1 + hashed(&admitted_a)) + (1 + hashed(&prelude)) + 9 + 8 * (9 + 1) + 4,
        8 * (64 + LOGICAL_SLOT_BYTES) + 2 * FOUR_SLOTS,
    );
    let refused = [
        module_resolution,
        prelude_admission,
        immutable_first,
        bill(
            18 + 2,
            (64 + 4 * LOGICAL_SLOT_BYTES) + (64 + 2 * LOGICAL_SLOT_BYTES),
        ),
        target_start,
        module_resolution,
        fresh_file(canonical, file, false),
        module_lookup,
        module_rest,
        target_rest,
        target_lookup,
    ]
    .into_iter()
    .try_fold(program_resolution, CompilerUsage::checked_add)
    .unwrap();
    for _ in 0..2 {
        let targets = request(2, 0);
        assert!(matches!(
            targets.admit_program_inputs(&db, program),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(targets.control.usage(), refused);
    }
    assert_eq!(db.query_counts(), Default::default());
    assert_eq!(db.arena_store().counts(), stored);
}
