mod analyze;

use super::*;

use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerError, CompilerLimits, CompilerRequest, CompilerUsage,
    LOGICAL_NODE_BYTES,
};
use crate::db::Database;
use crate::db::{AnalysisPurpose, AnalysisRole};

/// What a source phase pays beyond its own work: its publication, admitted
/// before the work (the result's shell and its retirement, the cell's
/// reference, record and account revalidation), and the two resolutions that read
/// its text.
pub(in crate::db) const SOURCE_PHASE_OVERHEAD: CompilerUsage = CompilerUsage {
    work: (1 + 1 + 1 + 1) + 2,
    storage: LOGICAL_NODE_BYTES,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

/// The lexer and parser bills of an empty source, each with its overhead.
const PARSE_DAG: CompilerUsage = CompilerUsage {
    work: 14 + EMPTY_PARSE_INSPECTION_WORK + 2 * SOURCE_PHASE_OVERHEAD.work,
    storage: 960 + EMPTY_PARSE_INSPECTION_STORAGE + 2 * SOURCE_PHASE_OVERHEAD.storage,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

const EMPTY_PARSE_INSPECTION_WORK: u64 = if cfg!(debug_assertions) {
    1 + (1 + 1 + 2 + 1)
} else {
    0
};
const EMPTY_PARSE_INSPECTION_STORAGE: u64 = if cfg!(debug_assertions) {
    3 * LOGICAL_NODE_BYTES + 2 * 4 * 8
} else {
    0
};
const EMPTY_LOWER_WORK: u64 = 2 + cfg!(debug_assertions) as u64;

/// The lexer, parser and lowering bills of an empty source, each with its overhead.
pub(in crate::db) const LOWER_DAG: CompilerUsage = CompilerUsage {
    work: PARSE_DAG.work + EMPTY_LOWER_WORK + SOURCE_PHASE_OVERHEAD.work,
    storage: PARSE_DAG.storage + 128 + SOURCE_PHASE_OVERHEAD.storage,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

/// A phase call on an input the operation was seeded with: the seed's lookup,
/// then the ledger's role and phase lookups, its entry visit and the retained
/// result.
pub(in crate::db) const KNOWN_PHASE_WORK: u64 = (8 + 1) + (8 + 1) + (8 + 1) + 1 + 1;

/// A request entry point over one source input.
type SourceCall = fn(&CompilerRequest, &Database, SourceFile) -> Result<(), CompilerError>;

fn request() -> CompilerRequest {
    CompilerRequest::new(CompilerLimits::default().validate().unwrap())
}

fn source(request: &CompilerRequest, db: &Database, path: &str, text: &str) -> SourceFile {
    SourceFile::new(request, db, path.into(), text.into()).unwrap()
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
    db: &Database,
    file: SourceFile,
    query: fn(&dyn Db, SourceFile) -> Result<Arc<CompletedPhase>, CompilerError>,
) -> Arc<CompletedPhase> {
    let request = request();
    let canonical = request.admit_source_input(db, file).unwrap();
    let role = AnalysisRole {
        root: canonical,
        purpose: AnalysisPurpose::Check,
    };
    let phase = operation::run(db, &request, &role, || {
        operation::seed_source(db, file)?;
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
    assert_eq!(
        node.exclusive,
        usage(EMPTY_LOWER_WORK, 128)
            .checked_add(SOURCE_PHASE_OVERHEAD)
            .unwrap()
    );
    assert_eq!(parse_usage.checked_add(node.exclusive).unwrap(), LOWER_DAG);
}

fn budget_error(request: &CompilerRequest) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits: request.control().limits(),
    }
}

/// A role's warm retention over a root of `root` bytes that the arena already
/// holds: the fingerprint, bucket lookup, candidate visit, resolution and byte
/// comparison, the purpose, the role lookup and retention, then the request
/// root's membership visit and lookup.
pub(in crate::db) fn warm_role_work(root: u64) -> u64 {
    (root + 2) + 9 + 1 + 1 + (1 + 2 * root) + 1 + 9 + 2 + (1 + 9)
}

/// While an owner keeps the source, a warm request finds the published cells
/// and pays the same bill for an alias as the cold one did. Two spellings of
/// one file with one text name one source version.
#[test]
fn actual_empty_frontend_has_the_same_cold_warm_and_spare_bill() {
    let db = Database::default();
    let owner = request();
    let first = source(&owner, &db, "empty.wzi", "");
    let spare = source(&owner, &db, "./empty.wzi", "");
    assert_eq!(first, spare);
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
    assert!(Arc::ptr_eq(&warm.parse(&db, first).unwrap(), &expected));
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
        let cold_db = Database::default();
        let cold_owner = request();
        let file = source(&cold_owner, &cold_db, "empty.wzi", "");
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
    let db = Database::default();
    let owner = request();
    let first = source(&owner, &db, "empty.wzi", "");
    let spare = source(&owner, &db, "./empty.wzi", "");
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
        let cold_db = Database::default();
        let cold_owner = request();
        let file = source(&cold_owner, &cold_db, "empty.wzi", "");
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

#[test]
fn nonempty_lowering_replays_its_bill_and_refusal_preserves_published_owners() {
    let text = "fn f() {\nlet x = 1\nx + 2\n}";
    let db = Database::default();
    let owner = request();
    let file = source(&owner, &db, "nonempty.wzi", text);
    let cold = request();
    let expected = cold.lower_source(&db, file).unwrap();
    cold.try_publish().unwrap();
    let phase = source_phase(&db, file, super::lower);
    let exclusive = phase.exclusive;
    let counts = db.query_counts();

    let warm = request();
    let actual = warm.lower_source(&db, file).unwrap();
    let bill = warm.control().usage();
    warm.try_publish().unwrap();
    assert!(Arc::ptr_eq(&actual, &expected));
    assert_eq!(source_phase(&db, file, super::lower).exclusive, exclusive);
    assert_eq!(db.query_counts(), counts);
    for (work_under, storage_under) in [(1, 0), (0, 1)] {
        let refused = limited_request(bill, work_under, storage_under);
        let error = budget_error(&refused);
        assert_eq!(refused.lower_source(&db, file).unwrap_err(), error);
        assert_eq!(refused.try_publish(), Err(error));
        assert_eq!(db.query_counts(), counts);
        assert_eq!(
            format!("{:?}", actual.module),
            format!("{:?}", expected.module)
        );
    }
    let cancelled = request();
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        cancelled.lower_source(&db, file).unwrap_err(),
        CompilerError::Cancelled
    );
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    assert_eq!(db.query_counts(), counts);
    let retry = request();
    assert!(Arc::ptr_eq(
        &retry.lower_source(&db, file).unwrap(),
        &expected
    ));
    retry.try_publish().unwrap();
    assert_eq!(db.query_counts(), counts);
}

#[test]
fn warm_phase_calls_cost_the_same_work_for_any_source_length() {
    let calls: [(&str, SourceCall); 2] = [
        ("lex", |request, db, file| request.lex(db, file).map(drop)),
        ("lower_source", |request, db, file| {
            request.lower_source(db, file).map(drop)
        }),
    ];
    let long = "w".repeat(4_096);
    for text in ["", long.as_str()] {
        for (name, call) in calls {
            let db = Database::default();
            let owner = request();
            let file = source(&owner, &db, "main.wzi", text);
            let warm = request();
            call(&warm, &db, file).unwrap();
            let before = warm.control().usage();
            call(&warm, &db, file).unwrap();
            let called = warm.control().usage().checked_sub(before).unwrap();
            let before = warm.control().usage();
            warm.admit_source_input(&db, file).unwrap();
            let admission = warm.control().usage().checked_sub(before).unwrap();
            // Beyond admission: the result handle's slot and retirement, the
            // binding visit, the role over "p\0main.wzi", the seed's lookup and
            // its map's first four slots, and the known phase.
            assert_eq!(
                called.checked_sub(admission).unwrap(),
                usage(
                    1 + 1 + warm_role_work("p\0main.wzi".len() as u64) + 9 + KNOWN_PHASE_WORK,
                    8 + 4 * 8
                ),
                "{name}, {} bytes",
                text.len()
            );
        }

        let db = Database::default();
        let owner = request();
        let file = source(&owner, &db, "main.wzi", text);
        let warm = request();
        let role = AnalysisRole {
            root: Arc::from("main.wzi"),
            purpose: AnalysisPurpose::Check,
        };
        warm.admit_source_input(&db, file).unwrap();
        let known = operation::run(&db, &warm, &role, || {
            operation::seed_source(&db, file)?;
            super::lex(&db, file)?;
            let before = warm.control().usage();
            super::lex(&db, file)?;
            Ok(warm.control().usage().checked_sub(before).unwrap())
        })
        .unwrap();
        assert_eq!(known, usage(KNOWN_PHASE_WORK, 0), "{} bytes", text.len());
    }
}

#[test]
fn an_operation_refuses_an_input_it_was_not_seeded_with() {
    let db = Database::default();
    let owner = request();
    let file = source(&owner, &db, "main.wzi", "");
    let module = ModuleFile::new(&owner, &db, "main.wzi", "", "main").unwrap();
    let role = AnalysisRole {
        root: Arc::from("main.wzi"),
        purpose: AnalysisPurpose::Check,
    };
    for analyze in [false, true] {
        let unseeded = request();
        unseeded.admit_module_input(&db, module).unwrap();
        let result = operation::run(&db, &unseeded, &role, || {
            if analyze {
                super::analyze(&db, module).map(drop)
            } else {
                super::lex(&db, file).map(drop)
            }
        });
        assert_eq!(result, Err(CompilerError::Invalidated), "analyze {analyze}");
        assert_eq!(unseeded.try_publish(), Err(CompilerError::Invalidated));
    }
    assert_eq!(db.query_counts(), crate::db::QueryCounts::default());
}

/// Nothing outlives the requests that own a source record: the record, its
/// texts and its cells go with the last request, while the result handed out
/// stays the caller's.
#[test]
fn source_records_and_their_cells_go_with_the_last_request_that_owned_them() {
    let db = Database::default();
    let cold = request();
    let file = source(&cold, &db, "empty.wzi", "");
    let lexed = cold.lex(&db, file).unwrap();
    let counts = db.arena_store().counts();
    assert_eq!(
        (counts.sources, counts.texts, counts.cache_cells),
        (1, 2, 1)
    );
    cold.try_publish().unwrap();
    drop(cold);
    let counts = db.arena_store().counts();
    assert_eq!(
        (
            counts.sources,
            counts.texts,
            counts.roots,
            counts.roles,
            counts.cache_cells
        ),
        (0, 0, 0, 0, 0)
    );
    assert_eq!(lexed.tokens.len(), 1);
    let root = crate::RootDatabase::default();
    assert_eq!(root.arena_counts(), Default::default());
}

/// A result handed out stays the caller's: it outlives its record, the record
/// of a changed input, and the database.
#[test]
fn lexed_results_outlive_their_records_a_changed_input_and_the_database() {
    let root = crate::RootDatabase::default();
    let lex = |text: &str| {
        let request = request();
        let lexed = root
            .with_database(|db| {
                let file = SourceFile::new(&request, db, "main.wzi".into(), text.into())?;
                request.lex(db, file)
            })
            .unwrap();
        request.try_publish().unwrap();
        lexed
    };
    let first = lex("a");
    let second = lex("bb");
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(root.query_counts().lex, 2);
    assert_eq!(root.arena_counts().sources, 0);
    drop(root);
    assert_eq!(first.tokens.last().unwrap().span.end, 1);
    assert_eq!(second.tokens.last().unwrap().span.end, 2);
}
