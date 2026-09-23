use super::*;
use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerRequest, CompilerUsage,
};
use crate::db::SalsaDatabase;
use crate::db::{AnalysisPurpose, AnalysisRole};

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerLimits::default().validate().unwrap())
}

fn source(db: &SalsaDatabase, path: &str, text: &str) -> SourceFile {
    let request = request();
    let source = SourceFile::new(&request, db, path.into(), text.into()).unwrap();
    request.try_publish().unwrap();
    source
}

fn limited_request(usage: CompilerUsage, work_under: u64, storage_under: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work: usage.work.checked_sub(work_under).unwrap(),
            storage: usage.storage.checked_sub(storage_under).unwrap(),
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

fn source_phase(
    db: &SalsaDatabase,
    file: SourceFile,
    query: fn(&dyn Db, SourceFile) -> Arc<CompletedPhase>,
) -> Arc<CompletedPhase> {
    let request = request();
    let (canonical, source) = request.admit_source_input(db, file).unwrap();
    let role = AnalysisRole {
        root: canonical,
        purpose: AnalysisPurpose::Check,
    };
    let phase = operation::run(db, &request, &role, || {
        operation::outcome(db, operation::seed_source(db, file, source));
        query(db, file)
    })
    .unwrap();
    request.try_publish().unwrap();
    phase
}

fn parse_dag_usage(node: &CompletedPhase) -> CompilerUsage {
    let PhaseDependencies::Parse { lex } = &node.dependencies else {
        panic!("parser returned another dependency topology")
    };
    assert!(matches!(&lex.dependencies, PhaseDependencies::Lex));
    lex.exclusive.checked_add(node.exclusive).unwrap()
}

/// The lexer and parser bills of an empty source, each with its phase's
/// two-unit record retention.
const PARSE_DAG: CompilerUsage = CompilerUsage {
    work: 15 + 2 * 2,
    storage: 960,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

fn assert_parse_dag(node: &CompletedPhase) {
    assert_eq!(parse_dag_usage(node), PARSE_DAG);
}

fn assert_lower_dag(node: &CompletedPhase) {
    let PhaseDependencies::Lower { lex, parse } = &node.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    let PhaseDependencies::Parse { lex: parse_lex } = &parse.dependencies else {
        panic!("parser returned another dependency topology")
    };
    assert!(Arc::ptr_eq(lex, parse_lex));
    let parse_usage = parse_dag_usage(parse);
    assert_eq!(parse_usage, PARSE_DAG);
    assert_eq!(node.exclusive, usage(2 + 2, 128));
    assert_eq!(
        parse_usage.checked_add(node.exclusive).unwrap(),
        usage(17 + 3 * 2, 1088)
    );
}

fn budget_error(request: &CompilerRequest) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits: request.control().limits(),
    }
}

#[test]
fn actual_empty_frontend_has_the_same_cold_warm_and_spare_bill() {
    let db = SalsaDatabase::default();
    let first = source(&db, "empty.wzi", "");
    let spare = source(&db, "./empty.wzi", "");
    let cold = request();
    let expected = cold.parse(&db, first).unwrap();
    let cold_first_usage = cold.control().usage();
    assert_parse_dag(&source_phase(&db, first, super::parse));
    assert!(Arc::ptr_eq(&cold.parse(&db, spare).unwrap(), &expected));
    let cold_alias_usage = cold
        .control()
        .usage()
        .checked_sub(cold_first_usage)
        .unwrap();
    cold.try_publish().unwrap();
    let counts = db.query_counts();

    let warm = request();
    assert_eq!(*warm.parse(&db, first).unwrap(), *expected);
    let warm_first_usage = warm.control().usage();
    assert_eq!(db.query_counts(), counts);
    assert!(Arc::ptr_eq(&warm.parse(&db, spare).unwrap(), &expected));
    let warm_alias_usage = warm
        .control()
        .usage()
        .checked_sub(warm_first_usage)
        .unwrap();
    assert_eq!(warm_alias_usage, cold_alias_usage);
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work_under, storage_under) in [(1, 0), (0, 1), (1, 1)] {
        let cold_db = SalsaDatabase::default();
        let file = source(&cold_db, "empty.wzi", "");
        let cold = limited_request(cold_first_usage, work_under, storage_under);
        let warm = limited_request(warm_first_usage, work_under, storage_under);
        let cold_error = budget_error(&cold);
        let warm_error = budget_error(&warm);
        assert_eq!(cold.parse(&cold_db, file), Err(cold_error.clone()));
        assert_eq!(warm.parse(&db, first), Err(warm_error.clone()));
        assert_eq!(cold.try_publish(), Err(cold_error));
        assert_eq!(warm.try_publish(), Err(warm_error));
    }
}

#[test]
fn actual_empty_lowering_replays_its_exclusive_and_shared_dependency_bills() {
    let db = SalsaDatabase::default();
    let first = source(&db, "empty.wzi", "");
    let spare = source(&db, "./empty.wzi", "");
    let cold = request();
    let expected = cold.lower_source(&db, first).unwrap();
    let cold_first_usage = cold.control().usage();
    assert_lower_dag(&source_phase(&db, first, super::lower));
    assert!(Arc::ptr_eq(
        &cold.lower_source(&db, spare).unwrap(),
        &expected
    ));
    let cold_alias_usage = cold
        .control()
        .usage()
        .checked_sub(cold_first_usage)
        .unwrap();
    cold.try_publish().unwrap();
    let counts = db.query_counts();

    let warm = request();
    assert!(Arc::ptr_eq(
        &warm.lower_source(&db, first).unwrap(),
        &expected
    ));
    let warm_first_usage = warm.control().usage();
    assert!(Arc::ptr_eq(
        &warm.lower_source(&db, spare).unwrap(),
        &expected
    ));
    let warm_alias_usage = warm
        .control()
        .usage()
        .checked_sub(warm_first_usage)
        .unwrap();
    assert_eq!(warm_alias_usage, cold_alias_usage);
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work_under, storage_under) in [(1, 0), (0, 1), (1, 1)] {
        let cold_db = SalsaDatabase::default();
        let file = source(&cold_db, "empty.wzi", "");
        let cold = limited_request(cold_first_usage, work_under, storage_under);
        let warm = limited_request(warm_first_usage, work_under, storage_under);
        let cold_error = budget_error(&cold);
        let warm_error = budget_error(&warm);
        assert_eq!(cold.lower_source(&cold_db, file).unwrap_err(), cold_error);
        assert_eq!(warm.lower_source(&db, first).unwrap_err(), warm_error);
        assert_eq!(cold.try_publish(), Err(cold_error));
        assert_eq!(warm.try_publish(), Err(warm_error));
    }
}

/// A phase call on an input the operation already knows: the cache lookup,
/// then the ledger's role and phase lookups, its entry visit and the retained
/// result.
const KNOWN_PHASE_WORK: u64 = (8 + 1) + (8 + 1) + (8 + 1) + 1 + 1;

#[test]
fn warm_phase_calls_cost_the_same_work_for_any_source_length() {
    let long = "w".repeat(4_096);
    for text in ["", long.as_str()] {
        let db = SalsaDatabase::default();
        let file = source(&db, "main.wzi", text);
        let warm = request();
        warm.lex(&db, file).unwrap();
        let before = warm.control().usage();
        warm.lex(&db, file).unwrap();
        let call = warm.control().usage().checked_sub(before).unwrap();
        let before = warm.control().usage();
        warm.admit_source_input(&db, file).unwrap();
        let admission = warm.control().usage().checked_sub(before).unwrap();
        // The role's warm retention over its canonical root: the fingerprint,
        // bucket lookup, candidate visit, resolution and byte comparison, the
        // purpose, the role lookup and retention, then the root's membership
        // visit and lookup.
        let root = "p\0main.wzi".len() as u64;
        let role = (root + 2) + 9 + 1 + 1 + (1 + 2 * root) + 1 + 9 + 2 + (1 + 9);
        // Beyond admission: the result handle's slot and retirement, the
        // binding visit, the role, the input cache's first four slots and its
        // lookup, and the known phase.
        assert_eq!(
            call.checked_sub(admission).unwrap(),
            usage(1 + 1 + role + 9 + KNOWN_PHASE_WORK, 8 + 4 * 8),
            "{} bytes",
            text.len()
        );

        let role = AnalysisRole {
            root: Arc::from("main.wzi"),
            purpose: AnalysisPurpose::Check,
        };
        let (_, source) = warm.admit_source_input(&db, file).unwrap();
        let known = operation::run(&db, &warm, &role, || {
            operation::outcome(&db, operation::seed_source(&db, file, source));
            super::lex(&db, file);
            let before = warm.control().usage();
            super::lex(&db, file);
            warm.control().usage().checked_sub(before).unwrap()
        })
        .unwrap();
        assert_eq!(known, usage(KNOWN_PHASE_WORK, 0), "{} bytes", text.len());
    }
}

#[test]
fn an_operation_refuses_an_input_it_was_not_seeded_with() {
    let db = SalsaDatabase::default();
    let file = source(&db, "main.wzi", "");
    let setup = request();
    let module = ModuleFile::new(&setup, &db, file, "main".into()).unwrap();
    setup.try_publish().unwrap();
    let role = AnalysisRole {
        root: Arc::from("main.wzi"),
        purpose: AnalysisPurpose::Check,
    };
    for analyze in [false, true] {
        let unseeded = request();
        unseeded.admit_module_input(&db, module).unwrap();
        let result = operation::run(&db, &unseeded, &role, || {
            if analyze {
                super::analyze(&db, module);
            } else {
                super::lex(&db, file);
            }
        });
        assert_eq!(result, Err(CompilerError::Invalidated), "analyze {analyze}");
        assert_eq!(unseeded.try_publish(), Err(CompilerError::Invalidated));
    }
    assert_eq!(db.query_counts(), crate::db::QueryCounts::default());
}

#[test]
fn source_records_outlive_the_requests_that_admitted_them_while_memos_hold_them() {
    let db = SalsaDatabase::default();
    let file = source(&db, "empty.wzi", "");
    let cold = request();
    let lexed = cold.lex(&db, file).unwrap();
    cold.try_publish().unwrap();
    drop(cold);
    let counts = db.arena_store().counts();
    assert_eq!(
        (counts.sources, counts.texts, counts.roots, counts.roles),
        (1, 2, 0, 0)
    );
    drop(lexed);
    assert_eq!(db.arena_store().counts().sources, 1);
    let root = crate::RootDatabase::default();
    assert_eq!(root.arena_counts(), Default::default());
}
