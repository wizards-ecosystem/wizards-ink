use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};

use super::*;
use crate::ast::Module;
use crate::compiler_control::{CompilerLimits, CompilerProfile, LOGICAL_NODE_BYTES};
use crate::db::Database;
use crate::db::SourceFile;
use crate::db::accounting::{AnalysisPurpose, AnalysisRole, ArenaStore};
use crate::lower::Lowered;
use crate::project::{AnalysisIdentity, ModuleData};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree};

fn request() -> Request {
    Request::new(CompilerLimits::default().validate().unwrap())
}

fn limited(usage: CompilerUsage) -> Request {
    Request::new(
        CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

fn input_source(owner: &Request, db: &Database, path: &str, text: &str) -> SourceFile {
    SourceFile::new(owner, db, path.into(), text.into()).unwrap()
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("ordinary.wzi"),
        purpose,
    }
}

fn check() -> AnalysisRole {
    role(AnalysisPurpose::Check)
}

/// Admits the input to the active request, whose root then owns its record,
/// and keys the record.
fn key(
    db: &dyn Db,
    file: SourceFile,
    phase: fn(SourceHandle) -> PhaseKey,
) -> Result<PhaseKey, CompilerError> {
    operation::context(db)
        .request
        .admit_source_input(db, file)?;
    Ok(phase(file.0))
}

/// The length of the input's text, read outside every bill.
fn end(db: &dyn Db, file: SourceFile) -> u32 {
    let unbounded = CompilerControl::new(CompilerProfile::INTERNAL_UNBOUNDED);
    let text = db.arena_store().source_text(&unbounded, file.0).unwrap();
    u32::try_from(text.len()).unwrap()
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

/// What a miss admits before its work to publish its result.
const PUBLISHED: CompilerUsage = CompilerUsage {
    work: PUBLICATION_WORK,
    storage: PUBLICATION_NODES * LOGICAL_NODE_BYTES,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

/// Each test phase's declared bill plus its publication.
fn exclusive(work: u64, storage: u64) -> CompilerUsage {
    usage(work, storage).checked_add(PUBLISHED).unwrap()
}

fn assert_lower_dag(node: &CompletedPhase) {
    assert_eq!(node.exclusive, exclusive(5, 40));
    let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    assert_eq!(lex.exclusive, exclusive(2, 16));
    assert!(matches!(&lex.dependencies, PhaseDependencies::Lex));
    assert_eq!(parse.exclusive, exclusive(3, 24));
    let PhaseDependencies::Parse { lex: parse_lex } = &parse.dependencies else {
        panic!("parser returned another dependency topology")
    };
    assert!(Arc::ptr_eq(lex, parse_lex));
}

// These fixed payload builders exercise the cells and their accounting, not
// frontend semantics. Each work starts by checking that the miss admitted its
// publication before it.
fn lex_phase(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    phase(db, key(db, file, PhaseKey::Lex)?, |meter| {
        assert_eq!(meter.exclusive()?, PUBLISHED);
        meter.charge(usage(1, 8))?;
        meter.charge(usage(1, 8))?;
        let end = end(db, file);
        let value = PhaseValue::Lex(Arc::new(Lexed {
            tokens: vec![Token {
                kind: TokenKind::Eof,
                span: Span::new(end, end),
            }],
            diagnostics: Vec::new(),
        }));
        Ok((value, PhaseDependencies::Lex))
    })
}

fn parse_phase(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    phase(db, key(db, file, PhaseKey::Parse)?, |meter| {
        assert_eq!(meter.exclusive()?, PUBLISHED);
        meter.charge(usage(1, 8))?;
        let lex = lex_phase(db, file)?;
        meter.charge(usage(2, 16))?;
        let end = end(db, file);
        let value = PhaseValue::Parse(Arc::new(Parsed {
            tree: SyntaxTree {
                nodes: vec![Node {
                    kind: NodeKind::Module,
                    span: Span::new(0, end),
                    children: vec![Child::Token(0)],
                }],
                root: NodeId(0),
            },
            diagnostics: Vec::new(),
            unparsed_holes: Vec::new(),
        }));
        Ok((value, PhaseDependencies::Parse { lex }))
    })
}

fn lower_phase(db: &dyn Db, file: SourceFile) -> Result<Arc<CompletedPhase>, CompilerError> {
    lower_with(db, file, |_| Ok(()))
}

/// The lowering builder with `during` run inside its work, after its children.
fn lower_with(
    db: &dyn Db,
    file: SourceFile,
    during: impl FnOnce(&PhaseMeter<'_>) -> Result<(), CompilerError>,
) -> Result<Arc<CompletedPhase>, CompilerError> {
    phase(db, key(db, file, PhaseKey::Lower)?, |meter| {
        assert_eq!(meter.exclusive()?, PUBLISHED);
        meter.charge(usage(2, 16))?;
        let lex = lex_phase(db, file)?;
        let parse = parse_phase(db, file)?;
        during(meter)?;
        meter.charge(usage(3, 24))?;
        let value = PhaseValue::Lower(Arc::new(Lowered {
            module: Module::default(),
            diagnostics: Vec::new(),
        }));
        Ok((value, PhaseDependencies::Lower { lex, parse }))
    })
}

fn retained_phase(
    db: &dyn Db,
    request: &Request,
    role: &AnalysisRole,
    node: &CompletedPhase,
) -> Arc<CompletedPhase> {
    let bound = request.bind(db).unwrap();
    let role = bound
        .store()
        .retain_role(request.control(), bound.root(), role)
        .unwrap();
    bound
        .ledger()
        .unwrap()
        .lookup(role, node.key())
        .unwrap()
        .unwrap()
}

#[test]
fn a_warm_parent_admits_all_children_without_double_billing_shared_dependencies() {
    let db = Database::default();
    let owner = request();
    let file = input_source(&owner, &db, "ordinary.wzi", "a");
    let cold = request();
    let original = operation::run(&db, &cold, &check(), || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&original);
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 1));
    assert_eq!(db.arena_store().counts().cache_cells, 3);

    let warm = request();
    let result = operation::run(&db, &warm, &check(), || lower_phase(&db, file)).unwrap();
    assert!(Arc::ptr_eq(&result, &original));
    assert_lower_dag(&result);
    assert_eq!(db.query_counts(), counts);
    let PhaseDependencies::Lower { lex, parse } = &result.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    for child in [lex, parse] {
        let retained = retained_phase(&db, &warm, &check(), child);
        assert!(Arc::ptr_eq(&retained, child));
    }
    drop(cold);
}

type SourceBuilder = fn(&dyn Db, SourceFile) -> Result<Arc<CompletedPhase>, CompilerError>;

/// Two inputs with one file and text are one source version. Each read of the
/// second runs in a request of its own while the first request still owns the
/// record, so only the cells can answer it.
#[test]
fn identical_inputs_share_one_record_and_its_cells() {
    let db = Database::default();
    let owner = request();
    let first = input_source(&owner, &db, "ordinary.wzi", "a");
    let second = input_source(&owner, &db, "./ordinary.wzi", "a");
    assert_eq!(first, second);
    let original = operation::run(&db, &owner, &check(), || lower_phase(&db, first)).unwrap();
    assert_lower_dag(&original);
    let counts = db.query_counts();
    let PhaseDependencies::Lower { lex, parse } = &original.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    let reads: [(SourceBuilder, &Arc<CompletedPhase>); 3] = [
        (lex_phase, lex),
        (parse_phase, parse),
        (lower_phase, &original),
    ];
    for (read, published) in reads {
        let reader = request();
        let found = operation::run(&db, &reader, &check(), || read(&db, second)).unwrap();
        assert!(Arc::ptr_eq(&found, published));
    }
    assert_eq!(db.query_counts(), counts);
    assert_eq!(db.arena_store().counts().sources, 1);
    drop(owner);
}

#[test]
fn sequential_roles_share_the_cells_but_each_owe_the_full_dag() {
    let db = Database::default();
    let request = request();
    let file = input_source(&request, &db, "ordinary.wzi", "a");
    let discovery = role(AnalysisPurpose::ImportDiscovery);
    let first = operation::run(&db, &request, &check(), || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&first);
    let counts = db.query_counts();
    let bound = request.bind(&db).unwrap();
    let discovery_handle = bound
        .store()
        .retain_role(request.control(), bound.root(), &discovery)
        .unwrap();
    assert!(
        bound
            .ledger()
            .unwrap()
            .lookup(discovery_handle, first.key())
            .unwrap()
            .is_none()
    );
    let before = request.control().usage();
    let second = operation::run(&db, &request, &discovery, || lower_phase(&db, file)).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    let replayed = request.control().usage().checked_sub(before).unwrap();
    let dag = exclusive(5, 40)
        .checked_add(exclusive(2, 16))
        .and_then(|total| total.checked_add(exclusive(3, 24)))
        .unwrap();
    assert!(replayed.checked_sub(dag).is_some());
    let PhaseDependencies::Lower { lex, parse } = &second.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    for node in [lex, parse, &second] {
        let retained = bound
            .ledger()
            .unwrap()
            .lookup(discovery_handle, node.key())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&retained, node));
    }
    assert_eq!(db.query_counts(), counts);
}

#[test]
fn cancellation_keeps_completed_children_published_and_a_retry_owes_their_bill() {
    let db = Database::default();
    let owner = request();
    let file = input_source(&owner, &db, "ordinary.wzi", "a");
    let cancelled = request();
    let handle = cancelled.control().cancel_handle();
    let completed_usage = Cell::new(CompilerUsage::default());
    let result = operation::run(&db, &cancelled, &check(), || {
        parse_phase(&db, file)?;
        completed_usage.set(cancelled.control().usage());
        assert!(handle.cancel());
        lower_phase(&db, file).map(drop)
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(cancelled.control().usage(), completed_usage.get());
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 0));
    assert_eq!(db.arena_store().counts().cache_cells, 2);

    let retry = request();
    let lowered = operation::run(&db, &retry, &check(), || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&lowered);
    assert_eq!(
        (
            db.query_counts().lex,
            db.query_counts().parse,
            db.query_counts().lower
        ),
        (1, 1, 1)
    );
    let lookup = retained_phase(&db, &retry, &check(), &lowered);
    assert!(Arc::ptr_eq(&lookup, &lowered));
    drop(cancelled);
}

/// A miss that ends early, by an error the work returns or by a panic,
/// publishes nothing; the next request computes and publishes the result.
#[test]
fn a_failed_or_panicking_miss_leaves_its_cell_empty_and_a_retry_publishes() {
    for panics in [false, true] {
        let db = Database::default();
        let owner = request();
        let file = input_source(&owner, &db, "ordinary.wzi", "a");
        let failing = request();
        let ended = catch_unwind(AssertUnwindSafe(|| {
            operation::run(&db, &failing, &check(), || {
                lower_with(&db, file, |_| {
                    if panics {
                        panic!("the lowering work panics");
                    }
                    Err(CompilerError::Invalidated)
                })
                .map(drop)
            })
        }));
        match ended {
            Ok(result) => {
                assert!(!panics);
                assert_eq!(result, Err(CompilerError::Invalidated));
            }
            Err(_) => assert!(panics),
        }
        let counts = db.query_counts();
        assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 1));
        assert_eq!(db.arena_store().counts().cache_cells, 2, "panics {panics}");

        let retry = request();
        let lowered = operation::run(&db, &retry, &check(), || lower_phase(&db, file)).unwrap();
        assert_lower_dag(&lowered);
        assert_eq!(db.query_counts().lower, 2);
        assert_eq!(db.arena_store().counts().cache_cells, 3);
        drop(failing);
    }
}

/// Every unit of a miss is admitted before its owner exists: one unit short
/// anywhere refuses with the typed outcome, and the exact bill publishes.
#[test]
fn a_miss_publishes_at_its_exact_bill_and_refuses_one_unit_short_anywhere() {
    let run_lower = |runner: &Request| {
        let db = Database::default();
        let owner = request();
        let file = input_source(&owner, &db, "ordinary.wzi", "a");
        let result = operation::run(&db, runner, &check(), || lower_phase(&db, file));
        let cells = db.arena_store().counts().cache_cells;
        (result, cells)
    };
    let measured = request();
    let (result, cells) = run_lower(&measured);
    assert_lower_dag(&result.unwrap());
    assert_eq!(cells, 3);
    let bill = measured.control().usage();

    let exact = limited(bill);
    let (result, cells) = run_lower(&exact);
    assert_lower_dag(&result.unwrap());
    assert_eq!((exact.control().usage(), cells), (bill, 3));

    let mut shorts = (0..bill.work)
        .map(|work| CompilerUsage { work, ..bill })
        .chain((0..bill.storage).map(|storage| CompilerUsage { storage, ..bill }));
    assert!(shorts.all(|short| {
        let refused = limited(short);
        let (result, _) = run_lower(&refused);
        matches!(result, Err(CompilerError::BudgetExceeded { .. }))
            && refused.control().usage().work <= short.work
            && refused.control().usage().storage <= short.storage
    }));
    // The last unit of work is the lowering's ledger admission, which follows
    // its publication: the request fails, and the complete result it paid for
    // stays published.
    let refused = limited(CompilerUsage {
        work: bill.work - 1,
        ..bill
    });
    let (_, cells) = run_lower(&refused);
    assert_eq!(cells, 3);
}

/// A refusal at the ledger admission, after publication, fails its request
/// and leaves the result it paid for to the next request, which replays its
/// bill and recomputes nothing.
#[test]
fn a_refusal_after_publication_leaves_the_paid_result_to_the_next_request() {
    let measured = request();
    let db = Database::default();
    let owner = request();
    let file = input_source(&owner, &db, "ordinary.wzi", "a");
    operation::run(&db, &measured, &check(), || lower_phase(&db, file)).unwrap();
    let bill = measured.control().usage();

    let db = Database::default();
    let owner = request();
    let file = input_source(&owner, &db, "ordinary.wzi", "a");
    let refused = limited(CompilerUsage {
        work: bill.work - 1,
        ..bill
    });
    let result = operation::run(&db, &refused, &check(), || lower_phase(&db, file));
    assert!(matches!(result, Err(CompilerError::BudgetExceeded { .. })));
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 1));
    assert_eq!(db.arena_store().counts().cache_cells, 3);

    let resumed = request();
    let lowered = operation::run(&db, &resumed, &check(), || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&lowered);
    assert_eq!(db.query_counts(), counts);
    assert!(
        resumed
            .control()
            .usage()
            .checked_sub(lowered.exclusive)
            .is_some()
    );
    drop(refused);
}

/// The store calls of a phase meter, each of which leases the store.
#[derive(Clone, Copy, Debug)]
enum StoreCall {
    Resolve,
    Text,
    Finish,
}

/// Begins an analysis of `file` whose key names a module over the lowered source.
fn analysis_meter(
    db: &dyn Db,
    file: SourceFile,
) -> Result<(PhaseMeter<'_>, Arc<CompletedPhase>), CompilerError> {
    let lower = lower_phase(db, file)?;
    let PhaseKey::Lower(source) = lower.key() else {
        panic!("lowering returned another key")
    };
    let active = operation::context(db);
    let module = active.bound.store().retain_module(
        active.request.control(),
        active.bound.root(),
        &Arc::from("ordinary"),
        &Arc::from("ordinary.wzi"),
        source,
        false,
    )?;
    let key = PhaseKey::Analyze { module, source };
    Ok((PhaseMeter::begin(db, key)?, lower))
}

fn call_store(
    meter: PhaseMeter<'_>,
    lower: Arc<CompletedPhase>,
    call: StoreCall,
) -> Result<(), CompilerError> {
    let PhaseKey::Analyze { module, source } = meter.key else {
        panic!("the meter analyzes a module")
    };
    match call {
        StoreCall::Resolve => meter.resolve_module(module).map(drop),
        StoreCall::Text => meter.source_text(source).map(drop),
        StoreCall::Finish => {
            let (PhaseValue::Lower(lowered), PhaseDependencies::Lower { lex, parse }) =
                (&lower.value, &lower.dependencies)
            else {
                panic!("lowering returned another phase")
            };
            let (PhaseValue::Lex(lexed), PhaseValue::Parse(parsed)) = (&lex.value, &parse.value)
            else {
                panic!("lowering depends on other phases")
            };
            let identity = AnalysisIdentity::new(
                Arc::from("ordinary"),
                Arc::from("ordinary.wzi"),
                Arc::from("a"),
                Arc::clone(lexed),
                Arc::clone(parsed),
                Arc::clone(lowered),
            );
            let value = ModuleData::from_analysis(
                "ordinary".into(),
                "ordinary.wzi".into(),
                "a".into(),
                identity,
                false,
            );
            meter
                .finish(
                    PhaseValue::Analyze(Arc::new(value)),
                    PhaseDependencies::Analyze {
                        lower: Arc::clone(&lower),
                    },
                )
                .map(drop)
        }
    }
}

/// With the database and every request gone nothing holds a record, and the
/// store still leases.
fn assert_released_and_usable(store: &ArenaStore) {
    let counts = store.counts();
    assert_eq!(
        (
            counts.texts,
            counts.sources,
            counts.modules,
            counts.programs,
            counts.roles,
            counts.roots,
            counts.cache_cells
        ),
        (0, 0, 0, 0, 0, 0, 0)
    );
    let control = CompilerControl::new(CompilerProfile::default());
    let root = store.create_root(&control).unwrap();
    store.release_root(root);
}

#[test]
fn cancellation_delivered_while_the_store_lease_is_held_publishes_nothing() {
    for call in [StoreCall::Resolve, StoreCall::Text, StoreCall::Finish] {
        let db = Database::default();
        let owner = request();
        let file = input_source(&owner, &db, "ordinary.wzi", "a");
        let store = Arc::clone(db.arena_store());
        let cancelled = request();
        let handle = cancelled.cancel_handle();
        let result = operation::run(&db, &cancelled, &check(), || {
            let (meter, lower) = analysis_meter(&db, file)?;
            let before = store.counts();
            store.inside_next_lease(move || {
                std::thread::scope(|scope| {
                    scope.spawn(|| assert!(handle.cancel()));
                });
            });
            assert_eq!(
                call_store(meter, lower, call),
                Err(CompilerError::Cancelled),
                "{call:?}"
            );
            assert_eq!(store.counts(), before, "{call:?}");
            Ok(())
        });
        assert_eq!(result, Err(CompilerError::Cancelled), "{call:?}");
        drop((db, cancelled, owner));
        assert_released_and_usable(&store);
    }
}

#[test]
fn a_panic_while_the_store_lease_is_held_returns_the_store_and_publishes_nothing() {
    for call in [StoreCall::Resolve, StoreCall::Text, StoreCall::Finish] {
        let db = Database::default();
        let owner = request();
        let file = input_source(&owner, &db, "ordinary.wzi", "a");
        let store = Arc::clone(db.arena_store());
        let panicking = request();
        let before = Cell::new(None);
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            operation::run(&db, &panicking, &check(), || {
                let (meter, lower) = analysis_meter(&db, file)?;
                before.set(Some(store.counts()));
                store.inside_next_lease(|| panic!("a panic inside the lease"));
                call_store(meter, lower, call)
            })
        }));
        assert!(unwound.is_err(), "{call:?}");
        assert_eq!(Some(store.counts()), before.get(), "{call:?}");
        assert!(store.mutex_is_available());
        drop((db, panicking, owner));
        assert_released_and_usable(&store);
    }
}

/// A handle to a released record is stale and refuses; an input made again is
/// a new record whose cells a later miss computes again.
#[test]
fn a_record_and_its_cells_die_with_their_last_owner_and_a_later_miss_recomputes() {
    let db = Database::default();
    let cold = request();
    let file = input_source(&cold, &db, "ordinary.wzi", "a");
    let original = operation::run(&db, &cold, &check(), || lower_phase(&db, file)).unwrap();
    assert_eq!(db.arena_store().counts().cache_cells, 3);
    drop(cold);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.sources,
            counts.roots,
            counts.roles,
            counts.cache_cells
        ),
        (0, 0, 0, 0)
    );
    let stale = request();
    assert_eq!(
        operation::run(&db, &stale, &check(), || lower_phase(&db, file)).map(drop),
        Err(CompilerError::Invalidated)
    );
    drop(stale);
    let later = request();
    let fresh = input_source(&later, &db, "ordinary.wzi", "a");
    assert_ne!(fresh, file);
    let again = operation::run(&db, &later, &check(), || lower_phase(&db, fresh)).unwrap();
    assert!(!Arc::ptr_eq(&again, &original));
    assert_lower_dag(&again);
    assert_eq!(db.query_counts().lower, 2);
    drop((later, again, original));
    assert_eq!(db.arena_store().counts().sources, 0);
}

#[test]
fn canonical_snapshot_precedes_publication_and_rejects_a_foreign_account() {
    for stale in [false, true] {
        let db = Database::default();
        let request = request();
        let file = input_source(&request, &db, "ordinary.wzi", "");
        let result = operation::run(&db, &request, &check(), || {
            let key = key(&db, file, PhaseKey::Lex)?;
            let mut meter = PhaseMeter::begin(&db, key)?;
            meter.charge(usage(7, 24))?;
            let expected = PUBLISHED.checked_add(usage(7, 24)).unwrap();
            assert_eq!(meter.exclusive()?, expected);
            if stale {
                let active = operation::context(&db);
                let mut foreign = crate::db::accounting::Ledger::new(CompilerControl::new(
                    CompilerProfile::INTERNAL_UNBOUNDED,
                ));
                meter.account = foreign.begin(active.role, key)?;
            }
            let value = PhaseValue::Lex(Arc::new(Lexed {
                tokens: Vec::new(),
                diagnostics: Vec::new(),
            }));
            let result = meter.finish(value, PhaseDependencies::Lex);
            if stale {
                assert_eq!(result.err(), Some(CompilerError::Invalidated));
                assert!(
                    db.arena_store()
                        .published(
                            &CompilerControl::new(CompilerProfile::INTERNAL_UNBOUNDED),
                            key
                        )?
                        .is_none()
                );
            } else {
                let node = result?;
                assert_eq!(node.exclusive, expected);
                assert_eq!(
                    operation::context(&db)
                        .bound
                        .ledger()?
                        .lookup(operation::context(&db).role, key)?
                        .unwrap()
                        .exclusive,
                    expected
                );
            }
            Ok(())
        });
        if stale {
            assert_eq!(result, Err(CompilerError::Invalidated));
        } else {
            result.unwrap();
            request.try_publish().unwrap();
        }
    }
}
