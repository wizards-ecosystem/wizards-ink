use super::*;

use std::sync::Weak;

use crate::db::accounting::arenas::Programs;

/// The record's resolution, then the retained reference's retirement.
const PUBLISHED_READ: u64 = 1 + 1;

/// A one-module program's fingerprint: its length, its module, its entry and fallback.
const PROGRAM_FINGERPRINT: u64 = 1 + 1 + 1;

/// `same_program` over one-module lists that differ: entry, length, the module.
const PROGRAM_MISMATCH: u64 = 1 + 1 + 1;

/// `same_program` over equal one-module lists: entry, length, the module, the fallback.
const PROGRAM_MATCH: u64 = 1 + 1 + 1 + 1;

/// The program record's resolution: the whole bill of reading a check cell.
const CHECK_READ: u64 = 1;

type CollidingPrograms = Programs<BuildHasherDefault<Collision>>;

/// Two modules over one source, from the arenas a program's handles index.
fn two_modules() -> (Arenas, ModuleHandle, ModuleHandle) {
    let budget = generous_control();
    let mut arenas = Arenas::default();
    let source = arenas
        .intern_source(&budget, &text("main.wzi"), &text(""))
        .unwrap();
    let mut module = |name: &str| {
        arenas
            .intern_module(&budget, &text(name), &text(name), source, false)
            .unwrap()
    };
    let a = module("a");
    let b = module("b");
    (arenas, a, b)
}

fn find_program<S: BuildHasher>(
    programs: &Programs<S>,
    budget: &dyn Budget,
    modules: &[ModuleHandle],
) -> Option<ProgramHandle> {
    let fingerprint = programs
        .fingerprint(budget, modules, 0, None, None)
        .unwrap();
    programs
        .find(budget, fingerprint, modules, 0, None, None)
        .unwrap()
}

fn insert_program<S: BuildHasher>(
    programs: &mut Programs<S>,
    budget: &dyn Budget,
    modules: &[ModuleHandle],
) -> ProgramHandle {
    let fingerprint = programs
        .fingerprint(budget, modules, 0, None, None)
        .unwrap();
    let found = programs
        .find(budget, fingerprint, modules, 0, None, None)
        .unwrap();
    assert_eq!(found, None);
    let prepared = programs.reserve(budget, fingerprint).unwrap();
    programs.insert(
        prepared,
        ProgramRecord {
            modules: modules.to_vec(),
            entry: 0,
            implicit_prelude: None,
            packages: None,
            fingerprint,
            position: 0,
            check: None,
        },
    )
}

#[test]
fn published_cells_live_and_die_with_their_records_which_results_never_own() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        fixture.publish(node);
    }
    let store = Arc::clone(&fixture.store);
    let counts = store.counts();
    assert_eq!(
        (
            counts.sources,
            counts.modules,
            counts.roots,
            counts.cache_cells
        ),
        (1, 1, 1, 4)
    );
    for node in graph.nodes() {
        let published = store
            .published(&generous_control(), node.key())
            .unwrap()
            .expect("a published cell");
        assert!(Arc::ptr_eq(&published, node));
    }
    let Fixture { control, root, .. } = fixture;
    drop(root);
    let counts = store.counts();
    assert_eq!(
        (
            counts.texts,
            counts.sources,
            counts.modules,
            counts.roots,
            counts.cache_cells
        ),
        (0, 0, 0, 0, 0)
    );
    // What is left is the graph itself: each node and the dependents that name it.
    for (node, references) in graph.nodes().into_iter().zip([3, 2, 2, 1]) {
        assert_eq!(Arc::strong_count(node), references);
    }
    drop((graph, control));
}

#[test]
fn reading_a_cell_charges_its_resolution_and_reference_and_refuses_one_under() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let key = graph.lower.key();
    let empty = control(1, 0);
    assert!(fixture.store.published(&empty, key).unwrap().is_none());
    assert_eq!(empty.usage(), usage(1, 0));
    fixture.publish(&graph.lower);
    let exact = control(PUBLISHED_READ, 0);
    let read = fixture.store.published(&exact, key).unwrap().unwrap();
    assert!(Arc::ptr_eq(&read, &graph.lower));
    assert_eq!(exact.usage(), usage(PUBLISHED_READ, 0));
    let short = control(PUBLISHED_READ - 1, 0);
    assert!(matches!(
        fixture.store.published(&short, key),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    drop(read);
    // The graph's own, the analysis's dependency and the cell's.
    assert_eq!(Arc::strong_count(&graph.lower), 3);
}

#[test]
fn a_cell_publishes_once_into_a_live_record_that_names_it() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    let PhaseKey::Analyze { module, source } = graph.analyze.key() else {
        panic!("the graph analyzes a module")
    };
    fixture.publish(&graph.lex);
    let other = fixture.source("other.wzi", "x");
    for key in [
        graph.lex.key(),
        PhaseKey::Analyze {
            module,
            source: other,
        },
    ] {
        let refused = generous_control();
        assert_eq!(
            fixture.store.prepare_cell(&refused, key).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(refused.poll(), Err(CompilerError::Invalidated));
    }
    assert_eq!(fixture.store.counts().cache_cells, 1);
    let stale = PhaseKey::Lex(source);
    let Fixture {
        control,
        store,
        root,
    } = fixture;
    drop(root);
    assert_eq!(store.counts().sources, 0);
    assert_eq!(
        store.prepare_cell(&generous_control(), stale).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        store.published(&generous_control(), stale).err(),
        Some(CompilerError::Invalidated)
    );
    drop(ScopedRoot::new(Arc::clone(&store), &control).unwrap());
}

#[test]
fn cancellation_or_a_panic_reading_a_cell_leaves_it_published_and_the_store_whole() {
    let probe_fixture = Fixture::new();
    let probe_graph = graph(&probe_fixture);
    probe_fixture.publish(&probe_graph.parse);
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    probe_fixture
        .store
        .published(&probe, probe_graph.parse.key())
        .unwrap()
        .unwrap();
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let fixture = Fixture::new();
        let graph = graph(&fixture);
        fixture.publish(&graph.parse);
        let probe = ProbeBudget::new(generous_control(), fault);
        let result = catch_unwind(AssertUnwindSafe(|| {
            fixture.store.published(&probe, graph.parse.key()).map(drop)
        }));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        assert_eq!(Arc::strong_count(&graph.parse), 3);
        let read = fixture
            .store
            .published(&generous_control(), graph.parse.key())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&read, &graph.parse));
    }
}

#[test]
fn colliding_programs_share_a_bucket_and_resolve_by_their_module_handles() {
    let (_arenas, a, b) = two_modules();
    let mut colliding = CollidingPrograms::default();
    let first = insert_program(&mut colliding, &generous_control(), &[a]);
    let budget = generous_control();
    let second = insert_program(&mut colliding, &budget, &[b]);
    assert_ne!(first, second);
    assert_eq!(colliding.buckets.len(), 1);
    // Fingerprint and bucket lookup, the first program's visit and comparison, then the slot.
    assert_eq!(
        budget.usage(),
        usage(
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MISMATCH) + 1 + (8 + 1),
            0
        )
    );

    let mut plain = Programs::<RandomState>::default();
    insert_program(&mut plain, &generous_control(), &[a]);
    let budget = generous_control();
    insert_program(&mut plain, &budget, &[b]);
    assert_eq!(plain.buckets.len(), 2);
    // No candidate to compare, and a fresh bucket's retirement and first slots.
    assert_eq!(
        budget.usage(),
        usage(
            PROGRAM_FINGERPRINT + (8 + 1) + 1 + (8 + 1) + 1,
            4 * LOGICAL_SLOT_BYTES
        )
    );

    for (modules, found, work) in [
        (
            [a],
            first,
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MATCH),
        ),
        (
            [b],
            second,
            PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MISMATCH) + (1 + 1 + PROGRAM_MATCH),
        ),
    ] {
        let budget = generous_control();
        assert_eq!(find_program(&colliding, &budget, &modules), Some(found));
        assert_eq!(budget.usage(), usage(work, 0));
    }

    assert!(colliding.release(first).is_some());
    let budget = generous_control();
    assert_eq!(find_program(&colliding, &budget, &[b]), Some(second));
    assert_eq!(
        budget.usage(),
        usage(PROGRAM_FINGERPRINT + (8 + 1) + (1 + 1 + PROGRAM_MATCH), 0)
    );
    assert_eq!(find_program(&colliding, &generous_control(), &[a]), None);
    assert!(colliding.release(second).is_some());
    assert_eq!(colliding.buckets.len(), 0);
}

#[test]
fn a_reused_slot_never_matches_a_key_from_before_its_release() {
    let fixture = Fixture::new();
    let control = generous_control();
    let mut ledger = Ledger::new(control);
    let role = fixture.role(AnalysisPurpose::Check);
    let stale = PhaseKey::Lex(fixture.source("main.wzi", ""));
    ledger.begin(role, stale).unwrap();
    let Fixture {
        control: setup,
        store,
        root,
    } = fixture;
    drop(root);
    assert_eq!(store.counts().sources, 0);
    let root = ScopedRoot::new(Arc::clone(&store), &setup).unwrap();
    let reused = PhaseKey::Lex(
        store
            .retain_source(&setup, root.root(), &text("other.wzi"), &text("x"))
            .unwrap(),
    );
    assert_ne!(reused, stale);
    assert!(ledger.lookup(role, reused).unwrap().is_none());
    ledger.begin(role, reused).unwrap();
    assert_eq!(
        ledger.begin(role, stale).err(),
        Some(CompilerError::Invalidated)
    );
}

#[test]
fn a_check_cell_reads_for_one_unit_and_publishes_once_into_a_live_program() {
    let fixture = Fixture::new();
    let program = fixture.program();
    let checked = checked_program();
    for published in [false, true] {
        if published {
            // Its revalidation was admitted before the work, so publishing charges nothing.
            let free = control(0, 0);
            fixture
                .store
                .prepare_check(&free, program)
                .unwrap()
                .publish(Arc::clone(&checked));
            assert_eq!(free.usage(), CompilerUsage::default());
            assert_eq!(fixture.store.counts().cache_cells, 1);
        }
        let exact = control(CHECK_READ, 0);
        let read = fixture.store.published_check(&exact, program).unwrap();
        assert_eq!(read.is_some(), published);
        assert!(read.is_none_or(|read| Arc::ptr_eq(&read, &checked)));
        assert_eq!(exact.usage(), usage(CHECK_READ, 0));
        let short = control(CHECK_READ - 1, 0);
        assert!(matches!(
            fixture.store.published_check(&short, program),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }
    let refused = generous_control();
    assert_eq!(
        fixture.store.prepare_check(&refused, program).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(refused.poll(), Err(CompilerError::Invalidated));
    assert_eq!(Arc::strong_count(&checked), 2);
    let Fixture {
        control: setup,
        store,
        root,
    } = fixture;
    drop(root);
    let counts = store.counts();
    assert_eq!((counts.programs, counts.cache_cells), (0, 0));
    assert_eq!(Arc::strong_count(&checked), 1);
    assert_eq!(
        store.published_check(&generous_control(), program).err(),
        Some(CompilerError::Invalidated)
    );
    assert_eq!(
        store.prepare_check(&generous_control(), program).err(),
        Some(CompilerError::Invalidated)
    );
    drop(ScopedRoot::new(Arc::clone(&store), &setup).unwrap());
}

#[test]
fn cancellation_or_a_panic_while_a_check_cell_is_leased_leaves_it_as_it_was() {
    let checked = checked_program();
    let published = |fixture: &Fixture| {
        let program = fixture.program();
        fixture.publish_check(program, &checked);
        program
    };
    let probe_fixture = Fixture::new();
    let program = published(&probe_fixture);
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    probe_fixture
        .store
        .published_check(&probe, program)
        .unwrap()
        .unwrap();
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    drop(probe_fixture);
    let faults =
        ProbeBudget::faults(charges, polls).chain((1..=charges).map(Fault::PanicAfterCharge));
    for fault in faults {
        let fixture = Fixture::new();
        let program = published(&fixture);
        let probe = ProbeBudget::new(generous_control(), fault);
        let result = catch_unwind(AssertUnwindSafe(|| {
            fixture.store.published_check(&probe, program).map(drop)
        }));
        match fault {
            Fault::PanicAfterCharge(_) => assert!(result.is_err()),
            _ => assert_eq!(result.unwrap(), Err(CompilerError::Cancelled)),
        }
        // The test's and the cell's: the interrupted read kept none.
        assert_eq!(Arc::strong_count(&checked), 2);
        let read = fixture
            .store
            .published_check(&generous_control(), program)
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&read, &checked));
    }

    let probe_fixture = Fixture::new();
    let program = probe_fixture.program();
    let probe = ProbeBudget::new(generous_control(), Fault::None);
    drop(probe_fixture.store.prepare_check(&probe, program).unwrap());
    let (charges, polls) = (probe.charges.get(), probe.polls.get());
    drop(probe_fixture);
    let faults = ProbeBudget::faults(charges, polls)
        .map(Some)
        .chain((1..=charges).map(|charge| Some(Fault::PanicAfterCharge(charge))))
        .chain([None]);
    for fault in faults {
        let fixture = Fixture::new();
        let program = fixture.program();
        let result = catch_unwind(AssertUnwindSafe(|| {
            if let Some(fault) = fault {
                let probe = ProbeBudget::new(generous_control(), fault);
                fixture.store.prepare_check(&probe, program).map(drop)
            } else {
                fixture
                    .store
                    .inside_next_lease(|| panic!("a panic inside the lease"));
                fixture
                    .store
                    .prepare_check(&generous_control(), program)
                    .map(drop)
            }
        }));
        match fault {
            Some(Fault::CancelAfterCharge(_) | Fault::CancelBeforePoll(_)) => {
                assert_eq!(result.unwrap(), Err(CompilerError::Cancelled));
            }
            _ => assert!(result.is_err()),
        }
        assert!(fixture.store.mutex_is_available());
        assert_eq!(fixture.store.counts().cache_cells, 0);
        assert!(
            fixture
                .store
                .published_check(&generous_control(), program)
                .unwrap()
                .is_none()
        );
        fixture.publish_check(program, &checked);
        assert_eq!(fixture.store.counts().cache_cells, 1);
    }
}

#[test]
fn a_release_returns_the_lease_before_dropping_what_a_freed_record_held() {
    let fixture = Fixture::new();
    let graph = graph(&fixture);
    for node in graph.nodes() {
        fixture.publish(node);
    }
    let PhaseKey::Analyze { module, .. } = graph.analyze.key() else {
        panic!("the graph analyzes a module")
    };
    let program = fixture.program_of(module);
    let checked = checked_program();
    fixture.publish_check(program, &checked);
    assert_eq!(fixture.store.counts().cache_cells, 5);
    let check = Arc::downgrade(&checked);
    let analysis = Arc::downgrade(&graph.analyze);
    let source_cells = [&graph.lex, &graph.parse, &graph.lower].map(Arc::downgrade);
    drop((graph, checked));

    let returns = Arc::new(Mutex::new(Vec::new()));
    let observed = Arc::clone(&returns);
    let watched = (
        Weak::clone(&check),
        Weak::clone(&analysis),
        source_cells.clone(),
    );
    let _observing = observe_returns(move |counts| {
        let (check, analysis, source_cells) = &watched;
        observed.lock().unwrap().push((
            counts,
            check.strong_count() > 0,
            analysis.strong_count() > 0,
            source_cells.iter().all(|cell| cell.strong_count() > 0),
        ));
    });
    let Fixture { store, root, .. } = fixture;
    drop(root);

    let returns = returns.lock().unwrap();
    let freeing = |freed: fn(&ArenaCounts) -> bool| {
        *returns
            .iter()
            .find(|(counts, ..)| freed(counts))
            .expect("a lease freed the record")
    };
    assert!(freeing(|counts| counts.programs == 0).1);
    assert!(freeing(|counts| counts.modules == 0).2);
    assert!(freeing(|counts| counts.sources == 0).3);
    assert_eq!(check.strong_count() + analysis.strong_count(), 0);
    assert!(source_cells.iter().all(|cell| cell.strong_count() == 0));
    let counts = store.counts();
    assert_eq!(
        (
            counts.programs,
            counts.modules,
            counts.sources,
            counts.cache_cells
        ),
        (0, 0, 0, 0)
    );
}

#[test]
fn programs_over_the_same_modules_are_told_apart_by_their_packages() {
    use crate::package::{PackageScope, Packages};
    let budget = generous_control();
    let (mut arenas, a, _) = two_modules();
    let scope = |label: &str| {
        Arc::new(PackageScope {
            label: label.to_string(),
            dependencies: Vec::new(),
        })
    };
    let one = Arc::new(Packages::of([scope("")]));
    let two = Arc::new(Packages::of([scope(""), scope("lib")]));
    let mut intern = |packages: Option<&Arc<Packages>>| {
        arenas
            .intern_program(&budget, &[a], 0, None, packages)
            .unwrap()
    };
    let plain = intern(None);
    let first = intern(Some(&one));
    let second = intern(Some(&two));
    assert_ne!(plain, first);
    assert_ne!(first, second);
    assert_eq!(first, intern(Some(&one)));
    assert_eq!(plain, intern(None));
}
