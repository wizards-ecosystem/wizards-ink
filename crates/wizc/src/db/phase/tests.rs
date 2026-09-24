use std::cell::Cell;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::Ordering;

use super::*;
use crate::ast::Module;
use crate::compiler_control::{CompilerLimits, CompilerProfile};
use crate::db::SalsaDatabase;
use crate::db::SourceFile;
use crate::db::accounting::{AnalysisPurpose, AnalysisRole, ArenaStore, SourceHandle};
use crate::lower::Lowered;
use crate::project::{AnalysisIdentity, ModuleData};
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree};
use salsa::{Database, Setter};

fn request() -> Request {
    Request::new(CompilerLimits::default().validate().unwrap())
}

fn input_source(db: &SalsaDatabase, path: &str, text: &str) -> SourceFile {
    let request = request();
    let file = SourceFile::new(&request, db, path.into(), text.into()).unwrap();
    request.try_publish().unwrap();
    file
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("ordinary.wzi"),
        purpose,
    }
}

/// Admits the input's text to the active request and keys it in the arena.
fn key(db: &dyn Db, file: SourceFile, phase: fn(SourceHandle) -> PhaseKey) -> PhaseKey {
    let active = operation::context(db);
    let admitted = operation::outcome(
        db,
        active
            .request
            .source_admission(file.path(db), file.text(db)),
    );
    phase(operation::outcome(
        db,
        active.bound.store().retain_source(
            active.request.control(),
            active.bound.root(),
            &admitted.file,
            &admitted.text,
        ),
    ))
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

/// Each phase's declared bill plus the two units its record retention costs.
fn assert_lower_dag(node: &CompletedPhase) {
    assert_eq!(node.exclusive, usage(5 + 2, 40));
    let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    assert_eq!(lex.exclusive, usage(2 + 2, 16));
    assert!(matches!(&lex.dependencies, PhaseDependencies::Lex));
    assert_eq!(parse.exclusive, usage(3 + 2, 24));
    let PhaseDependencies::Parse { lex: parse_lex } = &parse.dependencies else {
        panic!("parser returned another dependency topology")
    };
    assert!(Arc::ptr_eq(lex, parse_lex));
}

fn lex_phase(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    get_or_memo(db, key(db, file, PhaseKey::Lex), || lex_memo(db, file))
}

fn parse_phase(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    get_or_memo(db, key(db, file, PhaseKey::Parse), || parse_memo(db, file))
}

fn lower_phase(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    get_or_memo(db, key(db, file, PhaseKey::Lower), || lower_memo(db, file))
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

// These fixed payload builders exercise phase accounting, not frontend semantics.
#[salsa::tracked(returns(clone), no_eq)]
fn lex_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().lex.fetch_add(1, Ordering::Relaxed);
    let key = key(db, file, PhaseKey::Lex);
    if let Some(node) = retained(db, &key) {
        return node;
    }
    let meter = operation::outcome(db, PhaseMeter::begin(db, key));
    operation::outcome(db, meter.charge(usage(1, 8)));
    operation::outcome(db, meter.charge(usage(1, 8)));
    let end = u32::try_from(file.text(db).len()).unwrap();
    let value = PhaseValue::Lex(Arc::new(Lexed {
        tokens: vec![Token {
            kind: TokenKind::Eof,
            span: Span::new(end, end),
        }],
        diagnostics: Vec::new(),
    }));
    operation::outcome(db, meter.finish(value, PhaseDependencies::Lex))
}

#[salsa::tracked(returns(clone), no_eq)]
fn parse_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().parse.fetch_add(1, Ordering::Relaxed);
    let key = key(db, file, PhaseKey::Parse);
    if let Some(node) = retained(db, &key) {
        return node;
    }
    let meter = operation::outcome(db, PhaseMeter::begin(db, key));
    operation::outcome(db, meter.charge(usage(1, 8)));
    let child = lex_phase(db, file);
    operation::outcome(db, meter.charge(usage(2, 16)));
    let end = u32::try_from(file.text(db).len()).unwrap();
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
    operation::outcome(
        db,
        meter.finish(value, PhaseDependencies::Parse { lex: child }),
    )
}

#[salsa::tracked(returns(clone), no_eq)]
fn lower_memo(db: &dyn Db, file: SourceFile) -> Arc<CompletedPhase> {
    db.query_counters().lower.fetch_add(1, Ordering::Relaxed);
    let key = key(db, file, PhaseKey::Lower);
    if let Some(node) = retained(db, &key) {
        return node;
    }
    let meter = operation::outcome(db, PhaseMeter::begin(db, key));
    operation::outcome(db, meter.charge(usage(2, 16)));
    let lexed = lex_phase(db, file);
    let parsed = parse_phase(db, file);
    operation::outcome(db, meter.charge(usage(3, 24)));
    let value = PhaseValue::Lower(Arc::new(Lowered {
        module: Module::default(),
        diagnostics: Vec::new(),
    }));
    operation::outcome(
        db,
        meter.finish(
            value,
            PhaseDependencies::Lower {
                lex: lexed,
                parse: parsed,
            },
        ),
    )
}

#[salsa::tracked(returns(copy))]
fn observed_end(db: &dyn Db, file: SourceFile) -> u32 {
    db.query_counters().check.fetch_add(1, Ordering::Relaxed);
    let node = lex_memo(db, file);
    let PhaseValue::Lex(value) = &node.value else {
        panic!("the test leaf returns its lexical payload")
    };
    value.tokens[0].span.end
}

#[test]
fn a_warm_parent_admits_all_children_without_double_billing_shared_dependencies() {
    let db = SalsaDatabase::default();
    let file = input_source(&db, "ordinary.wzi", "a");
    let role = role(AnalysisPurpose::Check);
    let cold = request();
    let original = operation::run(&db, &cold, &role, || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&original);
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 1));

    let warm = request();
    let result = operation::run(&db, &warm, &role, || lower_phase(&db, file)).unwrap();
    assert!(Arc::ptr_eq(&result, &original));
    assert_lower_dag(&result);
    assert_eq!(db.query_counts(), counts);
    let PhaseDependencies::Lower { lex, parse } = &result.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    let bound = warm.bind(&db).unwrap();
    let role = bound
        .store()
        .retain_role(warm.control(), bound.root(), &role)
        .unwrap();
    for child in [lex, parse] {
        let retained = bound
            .ledger()
            .unwrap()
            .lookup(role, child.key())
            .unwrap()
            .unwrap();
        assert!(Arc::ptr_eq(&retained, child));
    }
}

#[test]
fn identical_input_slots_reuse_the_retained_value_before_entering_a_memo() {
    let db = SalsaDatabase::default();
    let first = input_source(&db, "ordinary.wzi", "a");
    let second = input_source(&db, "ordinary.wzi", "a");
    assert!(first != second);
    let request = request();
    let role = role(AnalysisPurpose::Check);
    operation::run(&db, &request, &role, || {
        let original = lower_phase(&db, first);
        assert_lower_dag(&original);
        let counts = db.query_counts();
        assert!(Arc::ptr_eq(&original, &lower_phase(&db, second)));
        let PhaseDependencies::Lower { lex, parse } = &original.dependencies else {
            panic!("lowering returned another dependency topology")
        };
        assert!(Arc::ptr_eq(lex, &lex_phase(&db, second)));
        assert!(Arc::ptr_eq(parse, &parse_phase(&db, second)));
        assert_eq!(db.query_counts(), counts);
    })
    .unwrap();
}

#[test]
fn sequential_roles_share_the_owner_but_each_owe_the_full_dag() {
    let db = SalsaDatabase::default();
    let file = input_source(&db, "ordinary.wzi", "a");
    let request = request();
    let check = role(AnalysisPurpose::Check);
    let discovery = role(AnalysisPurpose::ImportDiscovery);
    let first = operation::run(&db, &request, &check, || lower_phase(&db, file)).unwrap();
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
    let second = operation::run(&db, &request, &discovery, || lower_phase(&db, file)).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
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
fn direct_dependency_revalidation_uses_the_guard_and_keeps_real_input_dependencies() {
    let mut db = SalsaDatabase::default();
    let first = input_source(&db, "ordinary.wzi", "a");
    let second = input_source(&db, "ordinary.wzi", "bb");
    let role = role(AnalysisPurpose::Check);
    let initial = request();
    assert_eq!(
        operation::run(&db, &initial, &role, || observed_end(&db, first)),
        Ok(1)
    );
    first.set_text(&mut db).to("bb".into());

    let next = request();
    operation::run(&db, &next, &role, || {
        let retained = lex_phase(&db, second);
        assert_eq!(observed_end(&db, first), 2);
        assert!(Arc::ptr_eq(&retained, &lex_memo(&db, first)));
    })
    .unwrap();
    assert_eq!((db.query_counts().lex, db.query_counts().check), (3, 2));

    first.set_text(&mut db).to("ccc".into());
    let last = request();
    assert_eq!(
        operation::run(&db, &last, &role, || observed_end(&db, first)),
        Ok(3)
    );
    assert_eq!((db.query_counts().lex, db.query_counts().check), (4, 3));
}

#[test]
fn cancellation_keeps_completed_children_pure_and_a_retry_owes_their_bill() {
    let db = SalsaDatabase::default();
    let file = input_source(&db, "ordinary.wzi", "a");
    let role = role(AnalysisPurpose::Check);
    let cancelled = request();
    let handle = cancelled.control().cancel_handle();
    let completed_usage = Cell::new(CompilerUsage::default());
    let result = operation::run(&db, &cancelled, &role, || {
        parse_phase(&db, file);
        completed_usage.set(cancelled.control().usage());
        assert!(handle.cancel());
        lower_phase(&db, file);
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(cancelled.control().usage(), completed_usage.get());
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 0));

    let retry = request();
    let lowered = operation::run(&db, &retry, &role, || lower_phase(&db, file)).unwrap();
    assert_lower_dag(&lowered);
    assert_eq!(
        (
            db.query_counts().lex,
            db.query_counts().parse,
            db.query_counts().lower
        ),
        (1, 1, 1)
    );
    let lookup = retained_phase(&db, &retry, &role, &lowered);
    assert!(Arc::ptr_eq(&lookup, &lowered));
}

/// The two store calls a phase meter makes, both of which lease the store.
#[derive(Clone, Copy, Debug)]
enum StoreCall {
    Resolve,
    Finish,
}

/// Begins an analysis of `file` whose key names a module over the lowered source.
fn analysis_meter(db: &dyn Db, file: SourceFile) -> (PhaseMeter<'_>, Arc<CompletedPhase>) {
    let lower = lower_phase(db, file);
    let PhaseKey::Lower(source) = lower.key() else {
        panic!("lowering returned another key")
    };
    let active = operation::context(db);
    let module = operation::outcome(
        db,
        active.bound.store().retain_module(
            active.request.control(),
            active.bound.root(),
            &Arc::from("ordinary"),
            &Arc::from("ordinary.wzi"),
            source,
            false,
        ),
    );
    let key = PhaseKey::Analyze { module, source };
    (operation::outcome(db, PhaseMeter::begin(db, key)), lower)
}

fn call_store(
    meter: PhaseMeter<'_>,
    lower: Arc<CompletedPhase>,
    call: StoreCall,
) -> Result<(), CompilerError> {
    let PhaseKey::Analyze { module, .. } = meter.key else {
        panic!("the meter analyzes a module")
    };
    match call {
        StoreCall::Resolve => meter.resolve_module(module).map(drop),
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
            counts.roots
        ),
        (0, 0, 0, 0, 0, 0)
    );
    let control = CompilerControl::new(CompilerProfile::default());
    let root = store.create_root(&control).unwrap();
    store.release_root(root);
}

#[test]
fn cancellation_delivered_while_the_store_lease_is_held_surfaces_as_an_error() {
    for call in [StoreCall::Resolve, StoreCall::Finish] {
        let db = SalsaDatabase::default();
        let file = input_source(&db, "ordinary.wzi", "a");
        let store = Arc::clone(db.arena_store());
        let cancelled = request();
        let handle = cancelled.cancel_handle();
        let result = operation::run(&db, &cancelled, &role(AnalysisPurpose::Check), || {
            let (meter, lower) = analysis_meter(&db, file);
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
        });
        assert_eq!(result, Err(CompilerError::Cancelled), "{call:?}");
        drop((db, cancelled));
        assert_released_and_usable(&store);
    }
}

#[test]
fn a_revision_cancelled_while_the_store_lease_is_held_unwinds_after_the_lease_returns() {
    for call in [StoreCall::Resolve, StoreCall::Finish] {
        let db = SalsaDatabase::default();
        let file = input_source(&db, "ordinary.wzi", "a");
        let store = Arc::clone(db.arena_store());
        let token = db.cancellation_token();
        let request = request();
        let before = Cell::new(CompilerUsage::default());
        let unwound = catch_unwind(AssertUnwindSafe(|| {
            operation::run(&db, &request, &role(AnalysisPurpose::Check), || {
                let (meter, lower) = analysis_meter(&db, file);
                store.inside_next_lease(move || {
                    std::thread::scope(|scope| {
                        scope.spawn(|| token.cancel());
                    });
                });
                before.set(request.control().usage());
                let returned = call_store(meter, lower, call);
                panic!("{call:?} returned {returned:?} from a cancelled revision")
            })
        }));
        let payload = unwound.expect_err("a cancelled revision unwinds");
        assert!(
            matches!(
                payload.downcast_ref::<salsa::Cancelled>(),
                Some(salsa::Cancelled::Local)
            ),
            "{call:?}"
        );
        assert_eq!(request.control().stop_reason(), None, "{call:?}");
        // The whole store bill came before the unwind, so the operation ran to its
        // end and returned the lease: five resolutions, or two retentions of two
        // units each. A budget that unwound at its revision check would stop after
        // its first unit.
        let store_bill = match call {
            StoreCall::Resolve => 5,
            StoreCall::Finish => 2 * 2,
        };
        assert_eq!(
            request.control().usage().checked_sub(before.get()),
            Some(usage(store_bill, 0)),
            "{call:?}"
        );
        drop((db, request));
        assert_released_and_usable(&store);
    }
}

#[test]
fn a_meter_budgets_a_store_call_without_unwinding_on_a_cancelled_revision() {
    let db = SalsaDatabase::default();
    let file = input_source(&db, "ordinary.wzi", "a");
    let request = request();
    let unwound = catch_unwind(AssertUnwindSafe(|| {
        operation::run(&db, &request, &role(AnalysisPurpose::Check), || {
            let meter =
                operation::outcome(&db, PhaseMeter::begin(&db, key(&db, file, PhaseKey::Lex)));
            db.cancellation_token().cancel();
            let store_budget = Recorded(&meter);
            assert_eq!(Budget::charge(&store_budget, usage(1, 8)), Ok(()));
            assert_eq!(Budget::poll(&store_budget), Ok(()));
            assert_eq!(meter.exclusive.get(), usage(1, 8));
            let returned = meter.charge(usage(1, 8));
            panic!("a phase charge returned {returned:?} from a cancelled revision")
        })
    }));
    let payload = unwound.expect_err("a cancelled revision unwinds");
    assert!(matches!(
        payload.downcast_ref::<salsa::Cancelled>(),
        Some(salsa::Cancelled::Local)
    ));
}

#[test]
fn memoized_phases_keep_their_records_alive_across_requests() {
    let db = SalsaDatabase::default();
    let file = input_source(&db, "ordinary.wzi", "a");
    let role = role(AnalysisPurpose::Check);
    let cold = request();
    let original = operation::run(&db, &cold, &role, || lower_phase(&db, file)).unwrap();
    drop(cold);
    let counts = db.arena_store().counts();
    assert_eq!((counts.sources, counts.roots, counts.roles), (1, 0, 0));
    let warm = request();
    let again = operation::run(&db, &warm, &role, || lower_phase(&db, file)).unwrap();
    assert_eq!(again.key(), original.key());
    assert!(Arc::ptr_eq(&again, &original));
    drop((warm, again, original));
    assert_eq!(db.arena_store().counts().sources, 1);
    drop(db);
}
