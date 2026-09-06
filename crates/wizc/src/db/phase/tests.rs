use std::sync::atomic::Ordering;

use super::*;
use crate::RootDatabase;
use crate::ast::Module;
use crate::compiler_control::CompilerLimits;
use crate::db::SourceFile;
use crate::db::accounting::{AnalysisPurpose, SourceKey};
use crate::lower::Lowered;
use crate::span::Span;
use crate::syntax::kind::NodeKind;
use crate::syntax::lexer::Lexed;
use crate::syntax::parser::Parsed;
use crate::syntax::token::{Token, TokenKind};
use crate::syntax::tree::{Child, Node, NodeId, SyntaxTree};
use salsa::Setter;

fn request(work: u64, storage: u64) -> Request {
    Request::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("ordinary.wzi"),
        purpose,
    }
}

fn key(db: &dyn Db, file: SourceFile, phase: fn(SourceKey) -> PhaseKey) -> PhaseKey {
    phase(SourceKey {
        file: Arc::from(file.path(db).as_str()),
        text: Arc::from(file.text(db).as_str()),
    })
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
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

// These fixed payload builders exercise Salsa accounting, not frontend semantics.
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
    operation::outcome(db, meter.finish(value, []))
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
    operation::outcome(db, meter.finish(value, [child]))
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
    operation::outcome(db, meter.finish(value, [lexed, parsed]))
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
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    let role = role(AnalysisPurpose::Check);
    let cold = request(10, 80);
    let original = operation::run(&db, &cold, &role, || lower_phase(&db, file)).unwrap();
    assert_eq!(cold.control().usage(), usage(10, 80));
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 1));

    let warm = request(10, 80);
    let result = operation::run(&db, &warm, &role, || lower_phase(&db, file)).unwrap();
    assert!(Arc::ptr_eq(&result, &original));
    assert_eq!(warm.control().usage(), usage(10, 80));
    assert_eq!(db.query_counts(), counts);
    for child in &result.dependencies {
        let retained = warm.ledger().lookup(&role, &child.key).unwrap().unwrap();
        assert!(Arc::ptr_eq(&retained, child));
    }
}

#[test]
fn identical_input_slots_reuse_the_retained_value_before_entering_a_memo() {
    let db = RootDatabase::default();
    let first = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    let second = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    assert!(first != second);
    let request = request(10, 80);
    let role = role(AnalysisPurpose::Check);
    operation::run(&db, &request, &role, || {
        let original = lower_phase(&db, first);
        let counts = db.query_counts();
        assert!(Arc::ptr_eq(&original, &lower_phase(&db, second)));
        assert!(Arc::ptr_eq(
            &original.dependencies[0],
            &lex_phase(&db, second)
        ));
        assert!(Arc::ptr_eq(
            &original.dependencies[1],
            &parse_phase(&db, second)
        ));
        assert_eq!(db.query_counts(), counts);
    })
    .unwrap();
    assert_eq!(request.control().usage(), usage(10, 80));
}

#[test]
fn separate_handle_roles_share_the_request_but_each_owe_the_full_dag() {
    let db = RootDatabase::default();
    let cloned = db.clone();
    let file = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    let request = request(20, 160);
    let check = role(AnalysisPurpose::Check);
    let discovery = role(AnalysisPurpose::ImportDiscovery);
    let first = operation::run(&db, &request, &check, || lower_phase(&db, file)).unwrap();
    let counts = db.query_counts();
    assert!(
        request
            .ledger()
            .lookup(&discovery, &first.key)
            .unwrap()
            .is_none()
    );
    let second =
        operation::run(&cloned, &request, &discovery, || lower_phase(&cloned, file)).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(request.control().usage(), usage(20, 160));
    assert_eq!(db.query_counts(), counts);
}

#[test]
fn direct_dependency_revalidation_uses_the_guard_and_keeps_real_input_dependencies() {
    let mut db = RootDatabase::default();
    let first = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    let second = SourceFile::new(&db, "ordinary.wzi".into(), "bb".into());
    let role = role(AnalysisPurpose::Check);
    let initial = request(2, 16);
    assert_eq!(
        operation::run(&db, &initial, &role, || observed_end(&db, first)),
        Ok(1)
    );
    first.set_text(&mut db).to("bb".into());

    let next = request(2, 16);
    operation::run(&db, &next, &role, || {
        let retained = lex_phase(&db, second);
        assert_eq!(observed_end(&db, first), 2);
        assert!(Arc::ptr_eq(&retained, &lex_memo(&db, first)));
    })
    .unwrap();
    assert_eq!(next.control().usage(), usage(2, 16));
    assert_eq!((db.query_counts().lex, db.query_counts().check), (3, 2));

    first.set_text(&mut db).to("ccc".into());
    let last = request(2, 16);
    assert_eq!(
        operation::run(&db, &last, &role, || observed_end(&db, first)),
        Ok(3)
    );
    assert_eq!(last.control().usage(), usage(2, 16));
    assert_eq!((db.query_counts().lex, db.query_counts().check), (4, 3));
}

#[test]
fn cancellation_keeps_completed_children_pure_and_a_retry_owes_their_bill() {
    let db = RootDatabase::default();
    let file = SourceFile::new(&db, "ordinary.wzi".into(), "a".into());
    let role = role(AnalysisPurpose::Check);
    let cancelled = request(10, 80);
    let handle = cancelled.control().cancel_handle();
    let result = operation::run(&db, &cancelled, &role, || {
        parse_phase(&db, file);
        assert!(handle.cancel());
        lower_phase(&db, file);
    });
    assert_eq!(result, Err(CompilerError::Cancelled));
    assert_eq!(cancelled.control().usage(), usage(5, 40));
    let counts = db.query_counts();
    assert_eq!((counts.lex, counts.parse, counts.lower), (1, 1, 0));

    let retry = request(10, 80);
    operation::run(&db, &retry, &role, || lower_phase(&db, file)).unwrap();
    assert_eq!(retry.control().usage(), usage(10, 80));
    assert_eq!(
        (
            db.query_counts().lex,
            db.query_counts().parse,
            db.query_counts().lower
        ),
        (1, 1, 1)
    );
}
