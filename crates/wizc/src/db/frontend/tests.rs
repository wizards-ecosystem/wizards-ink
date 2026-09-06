use super::*;
use crate::RootDatabase;
use crate::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

fn request(work: u64, storage: u64) -> CompilerRequest {
    CompilerRequest::new(
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    )
}

#[test]
fn actual_empty_frontend_has_the_same_cold_warm_and_spare_bill() {
    let db = RootDatabase::default();
    let first = SourceFile::new(&db, "empty.wzi".into(), String::new());
    let spare = SourceFile::new(&db, "./empty.wzi".into(), String::new());
    let admission_work = 106 + if cfg!(windows) { 9 } else { 0 };
    let alias_work = 94 + if cfg!(windows) { 9 } else { 0 };
    let cold = request(15 + admission_work + alias_work, 960 + 423 + 182);
    let expected = cold.parse(&db, first).unwrap();
    assert_eq!(cold.control().usage().work, 15 + admission_work);
    assert_eq!(cold.control().usage().storage, 960 + 423);
    assert!(Arc::ptr_eq(&cold.parse(&db, spare).unwrap(), &expected));
    cold.try_publish().unwrap();
    let counts = db.query_counts();

    let warm = request(15 + admission_work + alias_work, 960 + 423 + 182);
    assert_eq!(*warm.parse(&db, first).unwrap(), *expected);
    assert_eq!(warm.control().usage().work, 15 + admission_work);
    assert_eq!(warm.control().usage().storage, 960 + 423);
    assert_eq!(db.query_counts(), counts);
    assert!(Arc::ptr_eq(&warm.parse(&db, spare).unwrap(), &expected));
    assert_eq!(warm.control().usage(), cold.control().usage());
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work, storage) in [(14, 960), (15, 959), (14, 959)] {
        let cold_db = RootDatabase::default();
        let file = SourceFile::new(&cold_db, "empty.wzi".into(), String::new());
        let cold = request(work + admission_work, storage + 423);
        let warm = request(work + admission_work, storage + 423);
        let expected = CompilerError::BudgetExceeded {
            accounting_version: 1,
            limits: cold.control().limits(),
        };
        assert_eq!(cold.parse(&cold_db, file), Err(expected.clone()));
        assert_eq!(warm.parse(&db, first), Err(expected.clone()));
        assert_eq!(cold.try_publish(), Err(expected.clone()));
        assert_eq!(warm.try_publish(), Err(expected));
    }
}

#[test]
fn actual_empty_lowering_replays_its_exclusive_and_shared_dependency_bills() {
    let db = RootDatabase::default();
    let first = SourceFile::new(&db, "empty.wzi".into(), String::new());
    let spare = SourceFile::new(&db, "./empty.wzi".into(), String::new());
    let admission_work = 106 + if cfg!(windows) { 9 } else { 0 };
    let alias_work = 94 + if cfg!(windows) { 9 } else { 0 };
    let cold = request(17 + admission_work + alias_work, 1088 + 423 + 182);
    let expected = cold.lower_source(&db, first).unwrap();
    assert_eq!(cold.control().usage().work, 17 + admission_work);
    assert_eq!(cold.control().usage().storage, 1088 + 423);
    assert!(Arc::ptr_eq(
        &cold.lower_source(&db, spare).unwrap(),
        &expected
    ));
    cold.try_publish().unwrap();
    let counts = db.query_counts();

    let warm = request(17 + admission_work + alias_work, 1088 + 423 + 182);
    assert!(Arc::ptr_eq(
        &warm.lower_source(&db, first).unwrap(),
        &expected
    ));
    assert!(Arc::ptr_eq(
        &warm.lower_source(&db, spare).unwrap(),
        &expected
    ));
    assert_eq!(warm.control().usage(), cold.control().usage());
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work, storage) in [(16, 1088), (17, 1087), (16, 1087)] {
        let cold_db = RootDatabase::default();
        let file = SourceFile::new(&cold_db, "empty.wzi".into(), String::new());
        let cold = request(work + admission_work, storage + 423);
        let warm = request(work + admission_work, storage + 423);
        let expected = CompilerError::BudgetExceeded {
            accounting_version: 1,
            limits: cold.control().limits(),
        };
        assert_eq!(cold.lower_source(&cold_db, file).unwrap_err(), expected);
        assert_eq!(warm.lower_source(&db, first).unwrap_err(), expected);
        assert_eq!(cold.try_publish(), Err(expected.clone()));
        assert_eq!(warm.try_publish(), Err(expected));
    }
}
