use std::panic::AssertUnwindSafe;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use salsa::{Database as _, Setter as _};

use super::{
    AnalysisPurpose, AnalysisRole, Db, ModuleFile, Program, RootDatabase, SalsaDatabase, SourceFile,
};
use crate::compiler_control::{
    CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
};

fn limited_request(work: u64, storage: u64) -> CompilerRequest {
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

fn setup_source(db: &dyn Db, text: &str) -> SourceFile {
    let request = CompilerRequest::new(CompilerProfile::default());
    let source = SourceFile::new(&request, db, "main.wzi".into(), text.into()).unwrap();
    request.try_publish().unwrap();
    source
}

fn setup_module(db: &dyn Db, source: SourceFile, name: &str) -> ModuleFile {
    let request = CompilerRequest::new(CompilerProfile::default());
    let module = ModuleFile::new(&request, db, source, name.into()).unwrap();
    request.try_publish().unwrap();
    module
}

fn setup_program(db: &dyn Db, text: &str) -> (SourceFile, Program) {
    let source = setup_source(db, text);
    let module = setup_module(db, source, "main");
    let request = CompilerRequest::new(CompilerProfile::default());
    let program = Program::new(&request, db, vec![module], 0).unwrap();
    request.try_publish().unwrap();
    (source, program)
}

fn check_role() -> AnalysisRole {
    AnalysisRole {
        root: Arc::from("main.wzi"),
        purpose: AnalysisPurpose::Check,
    }
}

#[test]
fn salsa_owned_inputs_do_not_claim_application_owned_usage() {
    let db = SalsaDatabase::default();
    let request = limited_request(0, 0);
    let source = SourceFile::new(&request, &db, "main.wzi".into(), String::new()).unwrap();
    let module = ModuleFile::new(&request, &db, source, "main".into()).unwrap();
    let program = Program::new(&request, &db, vec![module], 0).unwrap();

    assert_eq!(source.path(&db), "main.wzi");
    assert_eq!(module.name(&db), "main");
    assert!(program.files(&db).as_slice() == [module]);
    assert_eq!(request.usage(), CompilerUsage::default());
    request.try_publish().unwrap();
}

#[test]
fn cancelled_requests_cannot_create_salsa_inputs() {
    let db = SalsaDatabase::default();
    let source = setup_source(&db, "");
    let module = setup_module(&db, source, "main");

    let source_request = limited_request(0, 0);
    assert!(source_request.cancel_handle().cancel());
    assert_eq!(
        SourceFile::new(&source_request, &db, String::new(), String::new()).err(),
        Some(CompilerError::Cancelled)
    );

    let module_request = limited_request(0, 0);
    assert!(module_request.cancel_handle().cancel());
    assert_eq!(
        ModuleFile::new(&module_request, &db, source, String::new()).err(),
        Some(CompilerError::Cancelled)
    );

    let program_request = limited_request(0, 0);
    assert!(program_request.cancel_handle().cancel());
    assert_eq!(
        Program::new(&program_request, &db, vec![module], 0).err(),
        Some(CompilerError::Cancelled)
    );
}

#[test]
fn replacing_a_salsa_memo_preserves_external_results() {
    let mut root = RootDatabase::default();
    let source = root.with_database(|db| setup_source(db, "a"));

    let first_request = CompilerRequest::new(CompilerProfile::default());
    let first = root
        .with_database(|db| first_request.lex(db, source))
        .unwrap();
    first_request.try_publish().unwrap();
    let first_counts = root.query_counts();

    let warm_request = CompilerRequest::new(CompilerProfile::default());
    let warm = root
        .with_database(|db| warm_request.lex(db, source))
        .unwrap();
    warm_request.try_publish().unwrap();
    assert!(Arc::ptr_eq(&first, &warm));
    assert_eq!(root.query_counts(), first_counts);

    root.with_database_mut(|db| source.set_text(db).to("bb".into()));
    let second_request = CompilerRequest::new(CompilerProfile::default());
    let second = root
        .with_database(|db| second_request.lex(db, source))
        .unwrap();
    second_request.try_publish().unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(root.query_counts().lex, first_counts.lex + 1);

    root.with_database_mut(|db| db.trigger_lru_eviction());
    assert_eq!(first.tokens.last().unwrap().span.end, 1);
    assert_eq!(second.tokens.last().unwrap().span.end, 2);

    drop(root);
    assert_eq!(first.tokens.last().unwrap().span.end, 1);
    assert_eq!(second.tokens.last().unwrap().span.end, 2);
}

struct CancellableOutput(u32);

static CANCEL_NEXT: AtomicBool = AtomicBool::new(false);
static CANCELLABLE_EXECUTIONS: AtomicUsize = AtomicUsize::new(0);

#[salsa::tracked(returns(clone), no_eq)]
fn cancellable_cache(db: &dyn Db, input: SourceFile) -> Arc<CancellableOutput> {
    CANCELLABLE_EXECUTIONS.fetch_add(1, Ordering::Relaxed);
    if CANCEL_NEXT.swap(false, Ordering::Relaxed) {
        db.cancellation_token().cancel();
        db.unwind_if_revision_cancelled();
    }
    Arc::new(CancellableOutput(
        u32::try_from(input.text(db).len()).unwrap(),
    ))
}

#[test]
fn cancelled_salsa_query_is_retried_and_then_memoized() {
    let db = SalsaDatabase::default();
    let input = setup_source(&db, "seven!!");
    let executions = CANCELLABLE_EXECUTIONS.load(Ordering::Relaxed);
    CANCEL_NEXT.store(true, Ordering::Relaxed);

    let cancelled =
        db.attach(|db| salsa::Cancelled::catch(AssertUnwindSafe(|| cancellable_cache(db, input))));
    assert!(matches!(cancelled, Err(salsa::Cancelled::Local)));
    assert!(!db.cancellation_token().is_cancelled());

    let retry = db.attach(|db| cancellable_cache(db, input));
    assert_eq!(retry.0, 7);
    let warm = db.attach(|db| cancellable_cache(db, input));
    assert!(Arc::ptr_eq(&retry, &warm));
    assert_eq!(
        CANCELLABLE_EXECUTIONS.load(Ordering::Relaxed) - executions,
        2
    );

    drop(db);
    assert_eq!(retry.0, 7);
}

#[test]
fn cancelled_checked_program_request_does_not_run_the_check_query() {
    let db = SalsaDatabase::default();
    let (_, program) = setup_program(&db, "fn main() {}\n");
    let before = db.query_counts();
    let request = CompilerRequest::new(CompilerProfile::default());
    assert!(request.cancel_handle().cancel());
    assert!(matches!(
        request.checked_program_in(&db, program, &check_role()),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(db.query_counts(), before);
}

/// A check's records and cells, the program's own cell among them, go with the
/// request that owned them; the checked result stays the caller's.
#[test]
fn a_program_check_leaves_nothing_behind_once_its_request_is_gone() {
    let db = SalsaDatabase::default();
    let (_, program) = setup_program(&db, "fn main() {}\n");
    let request = CompilerRequest::new(CompilerProfile::default());
    let (checked, _) = request
        .checked_program_in(&db, program, &check_role())
        .unwrap();
    let during = db.arena_store().counts();
    assert_eq!((during.roots, during.roles, during.programs), (1, 1, 1));
    assert_eq!(during.cache_cells, 2 * 4 + 1);
    request.try_publish().unwrap();
    drop(request);
    let after = db.arena_store().counts();
    assert_eq!(
        (
            after.roots,
            after.roles,
            after.programs,
            after.sources,
            after.modules,
            after.cache_cells
        ),
        (0, 0, 0, 0, 0, 0)
    );
    // The buckets and the request's member set went with their last entries.
    assert_eq!(after.buckets, 0);
    assert!(after.logical_capacity < during.logical_capacity);
    assert_eq!(checked.modules[0].name, "main");
    drop(db);
}

/// After the first cycle both texts have inputs and versions, so every later
/// cycle is pure reuse: no record moves and no slot is freed. The session's two
/// roots own its active and spare programs.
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

#[test]
fn checked_cache_replacement_and_database_drop_preserve_external_results() {
    let mut db = SalsaDatabase::default();
    let (source, program) = setup_program(&db, "fn main() {}\n");
    let role = check_role();

    let first_request = CompilerRequest::new(CompilerProfile::default());
    let (first, _) = first_request
        .checked_program_in(&db, program, &role)
        .unwrap();
    first_request.try_publish().unwrap();
    let warm_request = CompilerRequest::new(CompilerProfile::default());
    let (warm, _) = warm_request
        .checked_program_in(&db, program, &role)
        .unwrap();
    warm_request.try_publish().unwrap();
    assert!(Arc::ptr_eq(&first, &warm));
    assert_eq!(db.query_counts().check, 1);

    source
        .set_text(&mut db)
        .to("fn main() { let changed = 1 }\n".into());
    let second_request = CompilerRequest::new(CompilerProfile::default());
    let (second, _) = second_request
        .checked_program_in(&db, program, &role)
        .unwrap();
    second_request.try_publish().unwrap();
    assert!(!Arc::ptr_eq(&first, &second));
    assert_eq!(db.query_counts().check, 2);

    db.trigger_lru_eviction();
    assert_eq!(first.modules[0].source, "fn main() {}\n");
    assert_eq!(second.modules[0].source, "fn main() { let changed = 1 }\n");

    drop(db);
    assert_eq!(first.modules[0].name, "main");
    assert_eq!(second.modules[0].name, "main");
}
