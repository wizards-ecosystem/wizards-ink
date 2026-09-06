use super::*;
use crate::RootDatabase;
use crate::compiler_control::{ACCOUNTING_VERSION, CompilerLimits, CompilerRequest};
use crate::db::{AnalysisPurpose, AnalysisRole};
use salsa::Setter;

fn request(work: u64, storage: u64) -> CompilerRequest {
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

fn admission_work() -> u64 {
    106 + if cfg!(windows) { 9 } else { 0 } + 47
}

fn repeated_work() -> u64 {
    62 + if cfg!(windows) { 9 } else { 0 } + 48
}

fn module(db: &RootDatabase, path: &str, name: &str, source: &str) -> ModuleFile {
    ModuleFile::new(
        db,
        SourceFile::new(db, path.into(), source.into()),
        name.into(),
    )
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: crate::project::file_key("empty.wzi").into(),
        purpose,
    }
}

#[test]
fn empty_analysis_retains_the_full_dag_and_exact_materialization_bill() {
    let db = RootDatabase::default();
    let first = module(&db, "empty.wzi", "empty", "");
    let spare = module(&db, "empty.wzi", "empty", "");
    let cold = request(32 + admission_work() + repeated_work(), 1302 + 981 + 171);
    let expected = cold.analyze(&db, first).unwrap();
    assert_eq!(expected.name, "empty");
    assert_eq!(expected.path, "empty.wzi");
    assert_eq!(expected.source, "");
    assert!(!expected.is_prelude());
    assert_eq!(cold.control().usage().work, 32 + admission_work());
    assert_eq!(cold.control().usage().storage, 1302 + 981);
    assert!(Arc::ptr_eq(&cold.analyze(&db, spare).unwrap(), &expected));
    cold.try_publish().unwrap();
    let counts = db.query_counts();
    assert_eq!(
        (
            counts.lex,
            counts.parse,
            counts.lower,
            counts.analyze,
            counts.check
        ),
        (1, 1, 1, 1, 0)
    );

    let warm = request(32 + admission_work() + repeated_work(), 1302 + 981 + 171);
    let same = warm.analyze(&db, first).unwrap();
    let reused = warm.analyze(&db, spare).unwrap();
    for actual in [same, reused] {
        assert!(Arc::ptr_eq(&actual, &expected));
        assert!(Arc::ptr_eq(
            actual.execution_identity(),
            expected.execution_identity()
        ));
        assert!(Arc::ptr_eq(&actual.lexed, &expected.lexed));
        assert!(Arc::ptr_eq(&actual.parsed, &expected.parsed));
        assert!(Arc::ptr_eq(&actual.lowered, &expected.lowered));
    }
    assert_eq!(warm.control().usage(), cold.control().usage());
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work, storage) in [(31, 1302), (32, 1269)] {
        let fresh_db = RootDatabase::default();
        let fresh = module(&fresh_db, "empty.wzi", "empty", "");
        for (database, input) in [(&fresh_db, fresh), (&db, first)] {
            let limited = request(work + admission_work(), storage + 981);
            let expected = CompilerError::BudgetExceeded {
                accounting_version: ACCOUNTING_VERSION,
                limits: limited.control().limits(),
            };
            assert_eq!(limited.analyze(database, input).err().unwrap(), expected);
            assert_eq!(limited.try_publish(), Err(expected));
        }
    }
}

#[test]
fn original_path_and_name_are_materialized_without_rebinding_shared_frontend_values() {
    let db = RootDatabase::default();
    let original = module(&db, "empty.wzi", "empty", "");
    let alias = module(&db, "./empty.wzi", "alias", "");
    let request = CompilerRequest::new(Default::default());
    let role = role(AnalysisPurpose::Check);
    let first = request.analyze_in(&db, original, &role).unwrap();
    let counts = db.query_counts();
    let second = request.analyze_in(&db, alias, &role).unwrap();
    assert_eq!(
        (second.name.as_str(), second.path.as_str()),
        ("alias", "./empty.wzi")
    );
    assert_eq!(first.name, "empty");
    assert_eq!(first.path, "empty.wzi");
    assert!(Arc::ptr_eq(&first.lexed, &second.lexed));
    assert!(Arc::ptr_eq(&first.parsed, &second.parsed));
    assert!(Arc::ptr_eq(&first.lowered, &second.lowered));
    assert!(!Arc::ptr_eq(
        first.execution_identity(),
        second.execution_identity()
    ));
    let next = db.query_counts();
    assert_eq!(
        (next.lex, next.parse, next.lower),
        (counts.lex, counts.parse, counts.lower)
    );
    assert_eq!(next.analyze, counts.analyze + 1);
    assert_eq!(
        request.control().usage().work,
        49 + admission_work() + 94 + if cfg!(windows) { 9 } else { 0 } + 63
    );
    assert_eq!(request.control().usage().storage, 1518 + 981 + 542);
}

#[test]
fn direct_validation_guard_records_every_real_module_input_before_retained_return() {
    for changed in 0..4 {
        let mut db = RootDatabase::default();
        let first = module(&db, "empty.wzi", "empty", "");
        let spare = module(&db, "empty.wzi", "empty", "");
        let request = CompilerRequest::new(Default::default());
        let role = role(AnalysisPurpose::Check);
        let original = request.analyze_in(&db, first, &role).unwrap();
        let retained =
            operation::run(&db, &request, &role, || analyzed(&analyze_memo(&db, spare))).unwrap();
        assert!(Arc::ptr_eq(&original, &retained));
        assert_eq!(db.query_counts().analyze, 2);
        request.try_publish().unwrap();
        let source = spare.source(&db);
        match changed {
            0 => {
                spare.set_name(&mut db).to("other".into());
            }
            1 => {
                source.set_path(&mut db).to("./empty.wzi".into());
            }
            2 => {
                source.set_text(&mut db).to("\n".into());
            }
            3 => {
                let replacement = SourceFile::new(&db, "other.wzi".into(), String::new());
                spare.set_source(&mut db).to(replacement);
            }
            _ => unreachable!(),
        }
        let fresh = CompilerRequest::new(Default::default());
        fresh.input_module_key(&db, spare).unwrap();
        let actual =
            operation::run(&db, &fresh, &role, || analyzed(&analyze_memo(&db, spare))).unwrap();
        assert_eq!(db.query_counts().analyze, 3);
        assert!(!Arc::ptr_eq(
            actual.execution_identity(),
            original.execution_identity()
        ));
        assert_eq!(actual.name, spare.name(&db).as_str());
        assert_eq!(actual.path, spare.source(&db).path(&db).as_str());
        assert_eq!(actual.source, spare.source(&db).text(&db).as_str());
        assert!(!actual.is_prelude());
        fresh.try_publish().unwrap();
    }
}

#[test]
fn authentic_module_fields_are_validated_on_warm_and_direct_memo_paths() {
    let canonical = include_str!("../../prelude.wzi");
    for direct in [false, true] {
        for changed in 0..4 {
            let mut db = RootDatabase::default();
            let first = CompilerRequest::new(Default::default());
            let input = crate::project::prelude_input(&first, &db).unwrap();
            let role = role(AnalysisPurpose::Check);
            let expected = first.analyze_in(&db, input, &role).unwrap();
            assert!(expected.is_prelude());
            first.try_publish().unwrap();
            let source = input.source(&db);
            match changed {
                0 => {
                    input.set_name(&mut db).to("display".into());
                }
                1 => {
                    source.set_path(&mut db).to("display.wzi".into());
                }
                2 => {
                    source.set_text(&mut db).to("\n".into());
                }
                3 => {
                    let replacement =
                        SourceFile::new(&db, crate::project::PRELUDE.into(), "\n".into());
                    input.set_source(&mut db).to(replacement);
                }
                _ => unreachable!(),
            }
            let stopped = CompilerRequest::new(Default::default());
            let result = if direct {
                operation::run(&db, &stopped, &role, || analyzed(&analyze_memo(&db, input)))
            } else {
                stopped.analyze_in(&db, input, &role)
            };
            assert_eq!(result.err(), Some(CompilerError::Invalidated));
            assert_eq!(stopped.try_publish(), Err(CompilerError::Invalidated));
            let cached = CompilerRequest::new(Default::default());
            assert_eq!(
                crate::project::prelude_input(&cached, &db).err(),
                Some(CompilerError::Invalidated)
            );

            input.set_name(&mut db).to(crate::project::PRELUDE.into());
            source.set_path(&mut db).to(crate::project::PRELUDE.into());
            source.set_text(&mut db).to(canonical.into());
            input.set_source(&mut db).to(source);
            let fresh = CompilerRequest::new(Default::default());
            fresh.input_module_key(&db, input).unwrap();
            let restored =
                operation::run(&db, &fresh, &role, || analyzed(&analyze_memo(&db, input))).unwrap();
            assert!(restored.is_prelude());
            assert_eq!(restored.name, crate::project::PRELUDE);
            assert_eq!(restored.path, crate::project::PRELUDE);
            assert_eq!(restored.source, canonical);
            fresh.try_publish().unwrap();
        }
    }
}

#[test]
fn equivalent_authentic_source_handles_keep_identity_and_track_the_replacement() {
    let canonical = include_str!("../../prelude.wzi");
    let mut db = RootDatabase::default();
    let first = CompilerRequest::new(Default::default());
    let input = crate::project::prelude_input(&first, &db).unwrap();
    let role = role(AnalysisPurpose::Check);
    let expected = first.analyze_in(&db, input, &role).unwrap();
    let replacement = SourceFile::new(&db, crate::project::PRELUDE.into(), canonical.into());
    input.set_source(&mut db).to(replacement);
    let actual =
        operation::run(&db, &first, &role, || analyzed(&analyze_memo(&db, input))).unwrap();
    assert!(actual.is_prelude());
    assert_eq!(actual.source, expected.source);
    assert!(Arc::ptr_eq(&actual, &expected));
    first.try_publish().unwrap();
    replacement.set_text(&mut db).to("\n".into());
    let stopped = CompilerRequest::new(Default::default());
    let result = operation::run(&db, &stopped, &role, || analyzed(&analyze_memo(&db, input)));
    assert_eq!(result.err(), Some(CompilerError::Invalidated));
    assert_eq!(stopped.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn analysis_roles_owe_separate_materializations_and_stopped_work_can_retry() {
    let db = RootDatabase::default();
    let input = module(&db, "empty.wzi", "empty", "");
    let stopped = request(31 + admission_work(), 1302 + 981);
    assert!(matches!(
        stopped.analyze(&db, input),
        Err(CompilerError::BudgetExceeded { .. })
    ));
    let counts = db.query_counts();
    let resumed = request(64 + admission_work() + repeated_work(), 2604 + 981 + 171);
    let first = resumed
        .analyze_in(&db, input, &role(AnalysisPurpose::Check))
        .unwrap();
    let after_retry = db.query_counts();
    assert_eq!(after_retry.analyze, counts.analyze + 1);
    assert_eq!(
        (after_retry.lex, after_retry.parse, after_retry.lower),
        (counts.lex, counts.parse, counts.lower)
    );
    let second = resumed
        .analyze_in(&db, input, &role(AnalysisPurpose::ImportDiscovery))
        .unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(db.query_counts(), after_retry);
    assert_eq!(
        resumed.control().usage().work,
        64 + admission_work() + repeated_work()
    );
    assert_eq!(resumed.control().usage().storage, 2604 + 981 + 171);
    assert_eq!(resumed.control().usage().modules, 1);
    resumed.try_publish().unwrap();
}

#[test]
fn import_occurrences_belong_to_the_shared_lowering_not_module_naming() {
    let source =
        "import std.io as console\nimport missing as missing\nimport missing as repeated\n";
    let db = RootDatabase::default();
    let first = module(&db, "imports.wzi", "imports", source);
    let other_name = ModuleFile::new(&db, first.source(&db), "renamed".into());
    let request = CompilerRequest::new(
        CompilerLimits {
            import_edges: 3,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let role = role(AnalysisPurpose::Check);
    let original = request.analyze_in(&db, first, &role).unwrap();
    let renamed = request.analyze_in(&db, other_name, &role).unwrap();
    assert_eq!(request.control().usage().import_edges, 3);
    assert!(Arc::ptr_eq(&original.lowered, &renamed.lowered));
    let limited = CompilerRequest::new(
        CompilerLimits {
            import_edges: 2,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert!(matches!(
        limited.analyze_in(&db, first, &role),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}
