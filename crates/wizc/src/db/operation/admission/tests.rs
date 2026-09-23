use std::sync::Arc;

use super::*;
use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_SLOT_BYTES};
use crate::db::operation::source::AdmittedSource;
use crate::db::operation::source::tests::{
    FOUR_SLOTS, FRESH_BUCKET_WORK, RECORD_STORAGE, bill, folding,
};
use crate::db::{SalsaDatabase, SourceFile};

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
fn module_admission_stops_with_the_registry_mutex_unlocked() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let request = Request::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let modules = Arc::clone(&request.modules);
    let observed = Arc::new(AtomicBool::new(false));
    let callback_observed = Arc::clone(&observed);
    let _registration = request
        .control
        .register_signal(move || {
            callback_observed.store(modules.try_lock().is_ok(), Ordering::SeqCst);
        })
        .unwrap();
    let source = AdmittedSource {
        file: Arc::from("p\0"),
        text: Arc::from(""),
    };
    let mut registry = request.module_registry().unwrap();

    assert!(matches!(
        registry.admit(request.control(), source, "", "", false),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(observed.load(Ordering::SeqCst));
}

#[test]
fn target_admission_stops_with_the_registry_mutex_unlocked() {
    use std::sync::atomic::{AtomicBool, Ordering};

    let request = Request::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let targets = Arc::clone(&request.targets);
    let observed = Arc::new(AtomicBool::new(false));
    let callback_observed = Arc::clone(&observed);
    let _registration = request
        .control
        .register_signal(move || {
            callback_observed.store(targets.try_lock().is_ok(), Ordering::SeqCst);
        })
        .unwrap();
    let key = target::AdmittedProgram {
        modules: Arc::from([]),
        entry: 0,
        implicit_prelude: None,
    };
    let mut registry = request.target_registry().unwrap();

    assert!(matches!(
        registry.admit(request.control(), key),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert!(observed.load(Ordering::SeqCst));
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

    let guarded = request
        .module_registry()
        .unwrap()
        .guard(
            request.control(),
            module.source.clone(),
            "main.wzi",
            "main",
            false,
        )
        .unwrap();
    assert_eq!(guarded, module);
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

fn module(db: &SalsaDatabase, name: &str) -> ModuleFile {
    let setup = Request::new(CompilerProfile::default());
    let source = SourceFile::new(&setup, db, format!("{name}.wzi"), String::new()).unwrap();
    let module = ModuleFile::new(&setup, db, source, name.to_string()).unwrap();
    setup.try_publish().unwrap();
    module
}

fn program(db: &SalsaDatabase, files: Vec<ModuleFile>, entry: usize) -> Program {
    let setup = Request::new(CompilerProfile::default());
    let program = Program::new(&setup, db, files, entry).unwrap();
    setup.try_publish().unwrap();
    program
}

#[test]
fn target_identity_keeps_order_multiplicity_entry_and_fallback() {
    let request = request(2, 6);
    let db = SalsaDatabase::default();
    let a = module(&db, "a");
    let b = module(&db, "b");
    let admit = |files, entry, fallback| {
        request
            .admit_program_inputs(&db, program(&db, files, entry), fallback)
            .map(|(program, _)| program)
    };
    let first = admit(vec![a, b], 0, None).unwrap();
    let spare = admit(vec![module(&db, "a"), module(&db, "b")], 0, None).unwrap();
    assert_eq!(first, spare);
    assert_eq!(request.control.usage().program_targets, 1);
    assert_ne!(first, admit(vec![b, a], 0, None).unwrap());
    assert_ne!(first, admit(vec![a, b], 1, None).unwrap());
    assert_ne!(first, admit(vec![a, a, b], 0, None).unwrap());
    assert_ne!(first, admit(vec![a, b], 0, Some(a)).unwrap());
    assert_ne!(first, admit(vec![a, b], usize::MAX, None).unwrap());
    assert_eq!(request.control.usage().modules, 2);
    assert_eq!(request.control.usage().program_targets, 6);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.programs,
            counts.modules,
            counts.sources,
            counts.roots
        ),
        (6, 2, 2, 1)
    );
    assert!(matches!(
        admit(vec![a], 0, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    drop(request);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.programs,
            counts.modules,
            counts.sources,
            counts.roots
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn zero_cardinality_limits_refuse_before_analysis_and_before_any_root() {
    let db = SalsaDatabase::default();
    let a = module(&db, "a");
    let program = program(&db, vec![a], 0);
    let file = "p\0a.wzi".len() as u64;
    // "a.wzi" as "p\0a.wzi": five scanned bytes, two leading scans, the prefix,
    // six offsets, and the component's check, folding and seven bytes copied
    // into eight.
    let canonical = 5 + 2 + (1 + 2) + 6 + 1 + folding(5) + file;
    // The source's admission: the entry, the canonical form, the file's and the
    // spelling's fingerprints and lookups, three records with the file's and
    // the spelling's copies, the tables' first slots, two fresh buckets, and
    // the commit.
    let source = bill(
        1 + canonical + (file + 2) + 9 + (5 + 2) + 9 + 3 + file + 5 + 2 * FRESH_BUCKET_WORK + 1,
        8 + 3 * RECORD_STORAGE + file + 5 + 3 * FOUR_SLOTS + 2 * 2 * FOUR_SLOTS,
    );
    // The target's first record and its loop's first visit, then the module's
    // entry and its file's fingerprint and lookup.
    let started = bill(1 + 1, 64)
        .checked_add(source)
        .and_then(|usage| usage.checked_add(bill(1 + (file + 2) + 9, 0)))
        .unwrap();

    let modules = request(0, 1);
    assert!(matches!(
        modules.admit_program_inputs(&db, program, None),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(modules.control.usage(), started);

    // With a module allowed it takes four records with the name's and the
    // spelling's copies, its file's fingerprint again, the first slots of its
    // versions, identities, file table and bucket map, a fresh bucket, and the
    // commit; the target then takes its ordered slots and the push, the loop's
    // closing visit, a record of one slot and its counts, and fingerprints its
    // one module (length and entry, the module's visit, four texts' lengths and
    // bytes, its origin, the fallback) and looks it up before refusing it.
    let module = CompilerUsage {
        work: 4 + 1 + 5 + (file + 2) + FRESH_BUCKET_WORK + 1,
        storage: 4 * RECORD_STORAGE + 1 + 5 + 5 * FOUR_SLOTS,
        modules: 1,
        ..CompilerUsage::default()
    };
    let target = bill(
        (1 + 1 + 1 + (1 + 1)) + (2 + (1 + ((1 + 1) + (1 + 5) + (1 + file) + 1 + 1)) + 1) + 9,
        FOUR_SLOTS + (64 + LOGICAL_SLOT_BYTES) + LOGICAL_SLOT_BYTES,
    );
    let refused = started
        .checked_add(module)
        .and_then(|usage| usage.checked_add(target))
        .unwrap();
    for _ in 0..2 {
        let targets = request(1, 0);
        assert!(matches!(
            targets.admit_program_inputs(&db, program, None),
            Err(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(targets.control.usage(), refused);
    }
    assert_eq!(db.query_counts(), Default::default());
    assert_eq!(db.arena_store().counts(), Default::default());
}
