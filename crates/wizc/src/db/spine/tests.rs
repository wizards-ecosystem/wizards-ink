use super::*;

use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use crate::compiler_control::{
    CompilerControl, CompilerLimits, CompilerProfile, CompilerUsage, LOGICAL_NODE_BYTES,
    LOGICAL_SLOT_BYTES,
};
use crate::db::accounting::ArenaCounts;
use crate::db::arena::tests::{Fault, ProbeBudget};
use crate::db::operation::Request;
use crate::db::root::RootHandle;
use crate::db::{AnalysisPurpose, AnalysisRole, Database, ModuleFile, Program, frontend, queries};

/// Two versions over one module each: two roots, two programs, two modules,
/// two sources, and the texts "main.wzi", "main" and the two sources' own.
const TWO_VERSIONS: (usize, usize, usize, usize, usize) = (2, 2, 2, 2, 4);

/// A root's slot is free in an arena that holds three, so a stage pays the
/// root's retirement and its record's (1 + 1), the program's retain and its
/// release (1 + 1), and the adoption: one unit, the member lookup (8 + 1),
/// the member's retirement, and the member set's first four slots.
const STAGE: CompilerUsage = bill(1 + 1 + 1 + 1 + 1 + (8 + 1) + 1, 4 * LOGICAL_SLOT_BYTES);

/// What a hit costs: the caller's result handle, its slot and retirement, and
/// the program record's resolution.
const HIT: CompilerUsage = bill(1 + 1, LOGICAL_SLOT_BYTES);

/// What a miss admits before its work: a hit's bill, the producer's three
/// shells and two handles with their six units of retirement, and the
/// record's revalidation at publication.
const MISS_ADMISSION: CompilerUsage = bill(
    HIT.work + 6 + CHECK_PUBLICATION_WORK,
    HIT.storage + 3 * LOGICAL_NODE_BYTES + 2 * LOGICAL_SLOT_BYTES,
);

/// The four phase cells of `main` and of the implicit prelude.
const PHASE_CELLS: usize = 2 * 4;

#[derive(Clone, Copy, Debug)]
enum CellLease {
    /// The read that finds the cell empty.
    Miss,
    /// The read that finds the cell published.
    Hit,
    /// The publication after the work.
    Publication,
}

fn generous() -> CompilerControl {
    CompilerControl::new(CompilerProfile::default())
}

fn limited(usage: CompilerUsage) -> CompilerControl {
    CompilerControl::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

fn root(db: &Database) -> ScopedRoot {
    ScopedRoot::new(Arc::clone(db.arena_store()), &generous()).unwrap()
}

/// A one-module program over `text`, owned by `owner` until it drops.
fn program(db: &Database, owner: &ScopedRoot, text: &str) -> ProgramVersion {
    let store = db.arena_store();
    let budget = generous();
    let source = store
        .retain_source(
            &budget,
            owner.root(),
            &Arc::from("main.wzi"),
            &Arc::from(text),
        )
        .unwrap();
    let module = store
        .retain_module(
            &budget,
            owner.root(),
            &Arc::from("main"),
            &Arc::from("main.wzi"),
            source,
            false,
        )
        .unwrap();
    ProgramVersion(
        store
            .retain_program(&budget, owner.root(), &[module], 0, None)
            .unwrap(),
    )
}

/// The live records, which say which versions are owned.
fn owned(counts: ArenaCounts) -> (usize, usize, usize, usize, usize) {
    (
        counts.roots,
        counts.programs,
        counts.modules,
        counts.sources,
        counts.texts,
    )
}

fn spare_root(versions: &Versions) -> Option<RootHandle> {
    versions.spare.as_ref().map(ScopedRoot::root)
}

/// Versions with "a" active and "b" spare, and a candidate "c" its maker owns.
fn staged(db: &Database) -> (Versions, ScopedRoot, ProgramVersion) {
    let maker = root(db);
    let mut versions = Versions::new(&generous(), db, program(db, &maker, "a")).unwrap();
    versions
        .stage(&generous(), db, program(db, &maker, "b"))
        .unwrap();
    let candidate = program(db, &maker, "c");
    (versions, maker, candidate)
}

const fn bill(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        operation_source_bytes: 0,
        modules: 0,
        import_edges: 0,
        program_targets: 0,
        diagnostics: 0,
        answer_bytes: 0,
    }
}

fn check_role() -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("main.wzi"),
        purpose: AnalysisPurpose::Check,
    }
}

fn limited_request(usage: CompilerUsage) -> Request {
    Request::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    )
}

/// The one-module program over `fn main() {}` and its implicit prelude, which
/// `request` makes and owns.
fn main_program(request: &Request, db: &Database) -> Result<Program, CompilerError> {
    let main = ModuleFile::new(request, db, "main.wzi", "fn main() {}\n", "main")?;
    Program::new(request, db, &[main], 0)
}

/// `checked_program_in` for the program `main_program` makes, with `ask` run
/// just before the program cell is asked, `during` as the first statement of
/// the check's work, and `after` once that work is done.
fn check_with(
    request: &Request,
    db: &Database,
    ask: impl FnOnce(),
    during: impl FnOnce(),
    after: impl FnOnce(),
) -> Result<Arc<CheckedProgram>, CompilerError> {
    let program = main_program(request, db)?;
    let inputs = request.admit_program_inputs(db, program)?;
    operation::run(db, request, &check_role(), || {
        for &(module, source) in &inputs.modules {
            operation::seed_module(db, module, source)?;
        }
        for &(module, _) in &inputs.modules {
            frontend::analyze(db, module)?;
        }
        ask();
        checked(db, program.0, || {
            during();
            let work = queries::check_work(db, &inputs);
            after();
            work
        })
    })
}

fn check(request: &Request, db: &Database) -> Result<Arc<CheckedProgram>, CompilerError> {
    check_with(request, db, || {}, || {}, || {})
}

/// The records, cells and buckets a store holds.
fn held(counts: ArenaCounts) -> [usize; 8] {
    [
        counts.texts,
        counts.sources,
        counts.modules,
        counts.programs,
        counts.roles,
        counts.roots,
        counts.cache_cells,
        counts.buckets,
    ]
}

#[test]
fn versions_own_the_active_and_the_staged_program_past_the_roots_that_made_them() {
    let db = Database::default();
    let maker = root(&db);
    let first = program(&db, &maker, "a");
    let mut versions = Versions::new(&generous(), &db, first).unwrap();
    assert!(!versions.has_spare());
    let second = program(&db, &maker, "b");
    versions.stage(&generous(), &db, second).unwrap();
    assert!(versions.has_spare());
    drop(maker);
    assert_eq!(owned(db.arena_store().counts()), TWO_VERSIONS);

    let active = versions.active.root();
    let spare = spare_root(&versions);
    versions.publish();
    assert_eq!(Some(versions.active.root()), spare);
    assert_eq!(spare_root(&versions), Some(active));
    let maker = root(&db);
    versions
        .stage(&generous(), &db, program(&db, &maker, "c"))
        .unwrap();
    drop(maker);
    // The staged version replaced the displaced "a", which nothing else owned.
    assert_eq!(owned(db.arena_store().counts()), TWO_VERSIONS);

    drop(versions);
    assert_eq!(owned(db.arena_store().counts()), (0, 0, 0, 0, 0));
}

#[test]
fn a_stage_has_an_exact_bill_and_one_unit_short_keeps_both_versions() {
    let measured = generous();
    {
        let db = Database::default();
        let (mut versions, _maker, candidate) = staged(&db);
        versions.stage(&measured, &db, candidate).unwrap();
    }
    let bill = measured.usage();
    let short_work = CompilerUsage {
        work: bill.work - 1,
        ..bill
    };
    let short_storage = CompilerUsage {
        storage: bill.storage - 1,
        ..bill
    };
    for (limits, refused) in [(bill, false), (short_work, true), (short_storage, true)] {
        let db = Database::default();
        let (mut versions, maker, candidate) = staged(&db);
        let spare = spare_root(&versions);
        let budget = limited(limits);
        let result = versions.stage(&budget, &db, candidate);
        if refused {
            assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
            assert_eq!(spare_root(&versions), spare);
        } else {
            result.unwrap();
            assert_eq!(budget.usage(), bill);
            assert_ne!(spare_root(&versions), spare);
        }
        drop(maker);
        assert_eq!(owned(db.arena_store().counts()), TWO_VERSIONS);
    }
}

#[test]
fn cancellation_or_a_panic_at_any_boundary_of_a_stage_keeps_both_versions() {
    let probe = ProbeBudget::new(generous(), Fault::None);
    {
        let db = Database::default();
        let (mut versions, _maker, candidate) = staged(&db);
        versions.stage(&probe, &db, candidate).unwrap();
    }
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let db = Database::default();
        let (mut versions, maker, candidate) = staged(&db);
        let spare = spare_root(&versions);
        let probe = ProbeBudget::new(generous(), fault);
        let result = catch_unwind(AssertUnwindSafe(|| versions.stage(&probe, &db, candidate)));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        assert_eq!(spare_root(&versions), spare);
        drop(maker);
        // "a" active and "b" spare, as before; "c" went with its maker.
        assert_eq!(owned(db.arena_store().counts()), TWO_VERSIONS);
        versions.publish();
        let later = root(&db);
        versions
            .stage(&generous(), &db, program(&db, &later, "d"))
            .unwrap();
        drop(later);
        assert_eq!(owned(db.arena_store().counts()), TWO_VERSIONS);
    }
}

#[test]
fn a_stage_and_a_first_version_charge_the_derived_bill() {
    let measured = generous();
    {
        let db = Database::default();
        let (mut versions, _maker, candidate) = staged(&db);
        versions.stage(&measured, &db, candidate).unwrap();
    }
    // Replacing a spare admits a result handle and resolves its root, member
    // and program before preparing any published inference retirement.
    let replacement = bill(
        STAGE.work + 1 + 1 + 1 + 1,
        STAGE.storage + LOGICAL_SLOT_BYTES,
    );
    assert_eq!(measured.usage(), replacement);
    // A first version's root takes the second slot of the same arena.
    let db = Database::default();
    let maker = root(&db);
    let version = program(&db, &maker, "a");
    let first = generous();
    let versions = Versions::new(&first, &db, version).unwrap();
    assert_eq!(first.usage(), STAGE);
    for short in [
        CompilerUsage {
            work: STAGE.work - 1,
            ..STAGE
        },
        CompilerUsage {
            storage: STAGE.storage - 1,
            ..STAGE
        },
    ] {
        assert!(matches!(
            Versions::new(&limited(short), &db, version),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    drop(maker);
    assert_eq!(owned(db.arena_store().counts()), (1, 1, 1, 1, 3));
    drop(versions);
    assert_eq!(held(db.arena_store().counts()), [0; 8]);
}

#[test]
fn a_miss_admits_the_cell_before_its_work_and_a_later_request_reads_the_cell() {
    let db = Database::default();
    let cold = Request::new(CompilerProfile::default());
    let asked = Cell::new(CompilerUsage::default());
    let worked = Cell::new(false);
    let first = check_with(
        &cold,
        &db,
        || asked.set(cold.usage()),
        || {
            assert_eq!(cold.usage().checked_sub(asked.get()), Some(MISS_ADMISSION));
            worked.set(true);
        },
        || {},
    )
    .unwrap();
    assert!(worked.get());
    let counts = db.query_counts();
    assert_eq!(counts.check, 1);
    assert_eq!(db.arena_store().counts().cache_cells, PHASE_CELLS + 1);

    // A second request, while the first still owns the program, is answered
    // by the cell alone.
    let warm = Request::new(CompilerProfile::default());
    let asked = Cell::new(CompilerUsage::default());
    let second = check_with(
        &warm,
        &db,
        || asked.set(warm.usage()),
        || panic!("a hit runs no work"),
        || {},
    )
    .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(warm.usage().checked_sub(asked.get()), Some(HIT));
    assert_eq!(db.query_counts(), counts);
    drop(cold);
}

#[test]
fn a_hit_and_a_miss_admission_have_exact_bills_and_refuse_one_unit_short() {
    let db = Database::default();
    let owner = Request::new(CompilerProfile::default());
    check(&owner, &db).unwrap();
    let measured = Request::new(CompilerProfile::default());
    let asked = Cell::new(CompilerUsage::default());
    check_with(&measured, &db, || asked.set(measured.usage()), || {}, || {}).unwrap();
    let hit = measured.usage();
    assert_eq!(hit.checked_sub(asked.get()), Some(HIT));
    let shorts = |usage: CompilerUsage| {
        [
            CompilerUsage {
                work: usage.work - 1,
                ..usage
            },
            CompilerUsage {
                storage: usage.storage - 1,
                ..usage
            },
        ]
    };
    let exact = limited_request(hit);
    check(&exact, &db).unwrap();
    assert_eq!(exact.usage(), hit);
    for short in shorts(hit) {
        let refused = limited_request(short);
        assert!(matches!(
            check(&refused, &db),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    assert_eq!(db.query_counts().check, 1);
    drop(owner);

    // A miss: one unit short of its admission refuses before the work starts
    // and publishes nothing; the exact admission reaches the work.
    let measured = Request::new(CompilerProfile::default());
    let asked = Cell::new(CompilerUsage::default());
    let cold_db = Database::default();
    check_with(
        &measured,
        &cold_db,
        || asked.set(measured.usage()),
        || {},
        || {},
    )
    .unwrap();
    let admission = asked.get().checked_add(MISS_ADMISSION).unwrap();
    let generous_storage = CompilerUsage {
        storage: CompilerLimits::V1.storage,
        ..admission
    };
    let generous_work = CompilerUsage {
        work: CompilerLimits::V1.work,
        ..admission
    };
    for (limits, reaches) in [
        (generous_storage, true),
        (shorts(generous_storage)[0], false),
        (generous_work, true),
        (shorts(generous_work)[1], false),
    ] {
        let db = Database::default();
        let request = limited_request(limits);
        let worked = Cell::new(false);
        let result = check_with(&request, &db, || {}, || worked.set(true), || {});
        assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
        assert_eq!(worked.get(), reaches, "{limits:?}");
        assert_eq!(db.arena_store().counts().cache_cells, PHASE_CELLS);
    }
}

/// A limit that ends anywhere in the check after the request took its program
/// reference, in the admission or in the work up to its last unit, leaves the
/// cell empty; once the request goes, nothing is left.
#[test]
fn limits_inside_a_check_leave_the_cell_empty_and_nothing_once_the_request_drops() {
    let db = Database::default();
    let measured = Request::new(CompilerProfile::default());
    let asked = Cell::new(CompilerUsage::default());
    check_with(&measured, &db, || asked.set(measured.usage()), || {}, || {}).unwrap();
    let full = measured.usage();
    let asked = asked.get();
    let span = full.work - asked.work;
    let work = (asked.work..=asked.work + MISS_ADMISSION.work)
        .chain([1, 2, 3].map(|quarter| asked.work + span * quarter / 4))
        .chain([full.work - 1])
        .map(|work| CompilerUsage { work, ..full });
    let storage = [
        asked.storage + LOGICAL_SLOT_BYTES - 1,
        asked.storage + MISS_ADMISSION.storage - 1,
        full.storage - 1,
    ]
    .map(|storage| CompilerUsage { storage, ..full });
    for limits in work.chain(storage) {
        let db = Database::default();
        let request = limited_request(limits);
        assert!(
            matches!(
                check(&request, &db),
                Err(CompilerError::BudgetExceeded { .. })
            ),
            "{limits:?}"
        );
        let counts = db.arena_store().counts();
        assert_eq!((counts.programs, counts.cache_cells), (1, PHASE_CELLS));
        drop(request);
        assert_eq!(held(db.arena_store().counts()), [0; 8], "{limits:?}");
        // The retry computes and publishes.
        let retry = Request::new(CompilerProfile::default());
        check(&retry, &db).unwrap();
        assert_eq!(db.arena_store().counts().cache_cells, PHASE_CELLS + 1);
    }
    let db = Database::default();
    let exact = limited_request(full);
    check(&exact, &db).unwrap();
    assert_eq!(exact.usage(), full);
}

#[test]
fn cancellation_or_a_panic_while_the_cell_is_leased_publishes_nothing_and_releases_everything() {
    for lease in [CellLease::Miss, CellLease::Hit, CellLease::Publication] {
        for panics in [false, true] {
            let db = Database::default();
            let store = Arc::clone(db.arena_store());
            let owner = Request::new(CompilerProfile::default());
            if matches!(lease, CellLease::Hit) {
                check(&owner, &db).unwrap();
            }
            let counts = db.query_counts();
            let request = Request::new(CompilerProfile::default());
            let handle = request.cancel_handle();
            let inject = || {
                if panics {
                    store.inside_next_lease(|| panic!("a panic inside the lease"));
                } else {
                    store.inside_next_lease(move || {
                        std::thread::scope(|scope| {
                            scope.spawn(|| assert!(handle.cancel()));
                        });
                    });
                }
            };
            let result = catch_unwind(AssertUnwindSafe(|| match lease {
                CellLease::Miss | CellLease::Hit => check_with(&request, &db, inject, || {}, || {}),
                CellLease::Publication => check_with(&request, &db, || {}, || {}, inject),
            }));
            let case = format!("{lease:?}, panics {panics}");
            match result {
                Ok(result) => {
                    assert!(!panics, "{case}");
                    assert_eq!(result.err(), Some(CompilerError::Cancelled), "{case}");
                }
                Err(_) => assert!(panics, "{case}"),
            }
            assert!(store.mutex_is_available(), "{case}");
            let published = usize::from(matches!(lease, CellLease::Hit));
            assert_eq!(
                store.counts().cache_cells,
                PHASE_CELLS + published,
                "{case}"
            );
            let checks = counts.check + u64::from(matches!(lease, CellLease::Publication));
            assert_eq!(db.query_counts().check, checks, "{case}");
            drop((request, owner));
            assert_eq!(held(store.counts()), [0; 8], "{case}");
            let retry = Request::new(CompilerProfile::default());
            check(&retry, &db).unwrap();
            assert_eq!(store.counts().cache_cells, PHASE_CELLS + 1, "{case}");
        }
    }
}

/// A check's records and cells, the program's own cell among them, go with
/// the request that owned them; the result stays the caller's. Every count the
/// store reports moves on the way.
#[test]
fn every_arena_count_moves_with_a_check_and_its_release() {
    let db = Database::default();
    let store = Arc::clone(db.arena_store());
    assert_eq!(store.counts(), ArenaCounts::default());
    let request = Request::new(CompilerProfile::default());
    let output = check(&request, &db).unwrap();
    let during = store.counts();
    assert!(held(during).iter().all(|&count| count > 0), "{during:?}");
    assert_eq!(during.cache_cells, PHASE_CELLS + 1);
    assert!(during.logical_capacity > 0);
    assert_eq!(during.free_slots, 0);
    drop(request);
    let after = store.counts();
    assert_eq!(held(after), [0; 8]);
    let freed = during.texts
        + during.sources
        + during.modules
        + during.programs
        + during.roles
        + during.roots;
    assert_eq!(after.free_slots, freed);
    // The buckets and the root's member set went with their last entries;
    // the arenas, their free lists and the indexes keep their slots.
    assert!(after.logical_capacity < during.logical_capacity);
    assert_eq!(output.modules[0].name, "main");

    // The next check reuses every freed slot and grows nothing.
    let again = Request::new(CompilerProfile::default());
    check(&again, &db).unwrap();
    assert_eq!(store.counts(), during);
}

/// Final destruction: what a database's roots kept, a session's versions among
/// them, goes with the last of them, and the store with it.
#[test]
fn final_destruction_releases_every_retained_output() {
    let db = Database::default();
    let store = Arc::downgrade(db.arena_store());
    let request = Request::new(CompilerProfile::default());
    let program = main_program(&request, &db).unwrap();
    let (output, version) = request
        .checked_program_in(&db, program, &check_role())
        .unwrap();
    let versions = Versions::new(&generous(), &db, version).unwrap();
    let kept = Arc::downgrade(&output);
    drop((output, request));
    assert!(kept.upgrade().is_some());
    drop(db);
    assert!(store.upgrade().is_some());
    drop(versions);
    assert!(store.upgrade().is_none());
    assert!(kept.upgrade().is_none());
}

/// A cancelled request checks nothing: it admits nothing, binds no root and
/// runs no query.
#[test]
fn a_cancelled_request_checks_nothing() {
    let db = Database::default();
    let owner = Request::new(CompilerProfile::default());
    let program = main_program(&owner, &db).unwrap();
    let before = (db.query_counts(), db.arena_store().counts());
    let request = Request::new(CompilerProfile::default());
    assert!(request.cancel_handle().cancel());
    assert!(matches!(
        request.checked_program_in(&db, program, &check_role()),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!((db.query_counts(), db.arena_store().counts()), before);
}

/// A checked result is the caller's: it outlives the records it was checked
/// over, a check of a changed program, and the database.
#[test]
fn checked_results_outlive_their_records_a_changed_program_and_the_database() {
    let db = Database::default();
    let check_text = |text: &str| {
        let request = Request::new(CompilerProfile::default());
        let main = ModuleFile::new(&request, &db, "main.wzi", text, "main").unwrap();
        let program = Program::new(&request, &db, &[main], 0).unwrap();
        let (checked, _) = request
            .checked_program_in(&db, program, &check_role())
            .unwrap();
        request.try_publish().unwrap();
        checked
    };
    let first = check_text("fn main() {}\n");
    let second = check_text("fn main() { let changed = 1 }\n");
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(db.query_counts().check, 2);
    assert_eq!(held(db.arena_store().counts()), [0; 8]);
    drop(db);
    assert_eq!(first.modules[0].source, "fn main() {}\n");
    assert_eq!(second.modules[0].source, "fn main() { let changed = 1 }\n");
}

/// After the first edit and revert, both texts have records that the session's
/// versions own, so every later cycle is pure reuse: no record moves and no
/// slot is freed.
#[test]
fn edit_and_revert_cycles_keep_every_arena_count_at_its_first_cycle_value() {
    use crate::api::Session;
    use crate::project::analyze_source;

    let original = "fn main() {}\n";
    let edited = "fn main() { let changed = 1 }\n";
    let mut session = Session::from_modules(
        vec![analyze_source("main", "main.wzi", original.to_string()).unwrap()],
        0,
    )
    .unwrap();
    let mut first = None;
    for cycle in 1..=6 {
        assert!(session.edit("main.wzi", edited.to_string()).unwrap());
        assert!(session.edit("main.wzi", original.to_string()).unwrap());
        let counts = session.retained().arenas;
        assert_eq!((counts.roots, counts.roles, counts.programs), (2, 0, 2));
        match first {
            None => first = Some(counts),
            Some(expected) => assert_eq!(counts, expected, "cycle {cycle}"),
        }
    }
}
