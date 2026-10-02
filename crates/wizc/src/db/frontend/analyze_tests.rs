use super::tests::{KNOWN_PHASE_WORK, LOWER_DAG, warm_role_work};
use super::*;
use crate::compiler_control::{
    ACCOUNTING_VERSION, CompilerLimits, CompilerRequest, CompilerUsage, LOGICAL_NODE_BYTES,
};
use crate::db::SalsaDatabase;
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

fn generous_request() -> CompilerRequest {
    CompilerRequest::new(CompilerLimits::V1.validate().unwrap())
}

fn limited_request(usage: CompilerUsage, work_under: u64, storage_under: u64) -> CompilerRequest {
    request(
        usage.work.checked_sub(work_under).unwrap(),
        usage.storage.checked_sub(storage_under).unwrap(),
    )
}

fn usage(work: u64, storage: u64) -> CompilerUsage {
    CompilerUsage {
        work,
        storage,
        ..CompilerUsage::default()
    }
}

/// The analysis of the empty module `empty` at `empty.wzi`: its materialization
/// (one unit, two nodes and nine slots, then the three texts copied, five and
/// nine bytes and none), its publication, and the five resolutions that read
/// the module's name, path and source.
const ANALYZE_EXCLUSIVE: CompilerUsage = CompilerUsage {
    work: (1 + 5 + 9) + (1 + 1 + 1) + 5,
    storage: (2 * LOGICAL_NODE_BYTES + 9 * 8 + 5 + 9) + LOGICAL_NODE_BYTES,
    operation_source_bytes: 0,
    modules: 0,
    import_edges: 0,
    program_targets: 0,
    diagnostics: 0,
    answer_bytes: 0,
};

fn analysis_dag() -> CompilerUsage {
    LOWER_DAG.checked_add(ANALYZE_EXCLUSIVE).unwrap()
}

fn analysis_phase(db: &SalsaDatabase, module: ModuleFile) -> Arc<CompletedPhase> {
    let request = generous_request();
    let (admitted, handle, source) = request.admit_module_input(db, module).unwrap();
    let role = AnalysisRole {
        root: admitted.source.file,
        purpose: AnalysisPurpose::Check,
    };
    let phase = operation::run(db, &request, &role, || {
        operation::seed_module(db, module, handle, source)?;
        super::analyze(db, module)
    })
    .unwrap();
    request.try_publish().unwrap();
    phase
}

fn assert_analysis_dag(node: &CompletedPhase) {
    let PhaseDependencies::Analyze { lower } = &node.dependencies else {
        panic!("analysis returned another dependency topology")
    };
    let PhaseDependencies::Lower { lex, parse } = &lower.dependencies else {
        panic!("lowering returned another dependency topology")
    };
    let PhaseDependencies::Parse { lex: parse_lex } = &parse.dependencies else {
        panic!("parser returned another dependency topology")
    };
    assert!(Arc::ptr_eq(lex, parse_lex));
    assert!(matches!(&lex.dependencies, PhaseDependencies::Lex));
    let lower_usage = lex
        .exclusive
        .checked_add(parse.exclusive)
        .and_then(|usage| usage.checked_add(lower.exclusive))
        .unwrap();
    assert_eq!(lower_usage, LOWER_DAG);
    assert_eq!(node.exclusive, ANALYZE_EXCLUSIVE);
    assert_eq!(
        lower_usage.checked_add(node.exclusive).unwrap(),
        analysis_dag()
    );
}

fn budget_error(request: &CompilerRequest) -> CompilerError {
    CompilerError::BudgetExceeded {
        accounting_version: ACCOUNTING_VERSION,
        limits: request.control().limits(),
    }
}

fn module(db: &SalsaDatabase, path: &str, name: &str, source: &str) -> ModuleFile {
    let request = generous_request();
    let source = SourceFile::new(&request, db, path.into(), source.into()).unwrap();
    let module = ModuleFile::new(&request, db, source, name.into()).unwrap();
    request.try_publish().unwrap();
    module
}

fn input_source(db: &SalsaDatabase, path: &str, text: &str) -> SourceFile {
    let request = generous_request();
    let source = SourceFile::new(&request, db, path.into(), text.into()).unwrap();
    request.try_publish().unwrap();
    source
}

fn module_for_source(db: &SalsaDatabase, source: SourceFile, name: &str) -> ModuleFile {
    let request = generous_request();
    let module = ModuleFile::new(&request, db, source, name.into()).unwrap();
    request.try_publish().unwrap();
    module
}

fn role(purpose: AnalysisPurpose) -> AnalysisRole {
    AnalysisRole {
        root: crate::project::file_key("empty.wzi").into(),
        purpose,
    }
}

/// Runs the analysis in an operation seeded with `module`, past the request's
/// own analysis entry point.
fn seeded_analysis(
    db: &SalsaDatabase,
    request: &CompilerRequest,
    role: &AnalysisRole,
    module: ModuleFile,
) -> Result<Arc<ModuleData>, CompilerError> {
    let (_, handle, source) = request.admit_module_input(db, module)?;
    let phase = operation::run(db, request, role, || {
        operation::seed_module(db, module, handle, source)?;
        super::analyze(db, module)
    })?;
    Ok(Arc::clone(analyzed(&phase)))
}

#[test]
fn empty_analysis_retains_the_full_dag_and_exact_materialization_bill() {
    let db = SalsaDatabase::default();
    let first = module(&db, "empty.wzi", "empty", "");
    let spare = module(&db, "empty.wzi", "empty", "");
    let cold = generous_request();
    let expected = cold.analyze(&db, first).unwrap();
    assert_eq!(expected.name, "empty");
    assert_eq!(expected.path, "empty.wzi");
    assert_eq!(expected.source, "");
    assert!(!expected.is_prelude());
    let cold_first_usage = cold.control().usage();
    assert_analysis_dag(&analysis_phase(&db, first));
    assert!(Arc::ptr_eq(&cold.analyze(&db, spare).unwrap(), &expected));
    let cold_alias_usage = cold
        .control()
        .usage()
        .checked_sub(cold_first_usage)
        .unwrap();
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

    let warm = generous_request();
    let same = warm.analyze(&db, first).unwrap();
    let warm_first_usage = warm.control().usage();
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
    let warm_alias_usage = warm
        .control()
        .usage()
        .checked_sub(warm_first_usage)
        .unwrap();
    assert_eq!(warm_alias_usage, cold_alias_usage);
    assert_eq!(db.query_counts(), counts);
    warm.try_publish().unwrap();

    for (work_under, storage_under) in [(1, 0), (0, 33)] {
        let fresh_db = SalsaDatabase::default();
        let fresh = module(&fresh_db, "empty.wzi", "empty", "");
        for (database, input, baseline) in [
            (&fresh_db, fresh, cold_first_usage),
            (&db, first, warm_first_usage),
        ] {
            let limited = limited_request(baseline, work_under, storage_under);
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
    let db = SalsaDatabase::default();
    let original = module(&db, "empty.wzi", "empty", "");
    let alias = module(&db, "./empty.wzi", "alias", "");
    let request = CompilerRequest::new(Default::default());
    let role = role(AnalysisPurpose::Check);
    let first = request.analyze_in(&db, original, &role).unwrap();
    let first_usage = request.control().usage();
    let counts = db.query_counts();
    let second = request.analyze_in(&db, alias, &role).unwrap();
    let second_usage = request.control().usage().checked_sub(first_usage).unwrap();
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
    assert_eq!(second_usage.modules, 1);
    let phase = analysis_phase(&db, alias);
    let PhaseValue::Analyze(value) = &phase.value else {
        panic!("analysis returned another phase value")
    };
    assert!(Arc::ptr_eq(value, &second));
    assert!(second_usage.checked_sub(phase.exclusive).is_some());
    request.try_publish().unwrap();
}

/// A module record is one version: equal inputs share it and its analysis,
/// and a change to any field of the input is a different record with its own.
#[test]
fn every_real_module_input_field_selects_its_own_analysis() {
    for changed in 0..4 {
        let mut db = SalsaDatabase::default();
        let first = module(&db, "empty.wzi", "empty", "");
        let spare = module(&db, "empty.wzi", "empty", "");
        let request = CompilerRequest::new(Default::default());
        let role = role(AnalysisPurpose::Check);
        let original = request.analyze_in(&db, first, &role).unwrap();
        let retained = seeded_analysis(&db, &request, &role, spare).unwrap();
        assert!(Arc::ptr_eq(&original, &retained));
        assert_eq!(db.query_counts().analyze, 1);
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
                let replacement = input_source(&db, "other.wzi", "");
                spare.set_source(&mut db).to(replacement);
            }
            _ => unreachable!(),
        }
        let fresh = CompilerRequest::new(Default::default());
        fresh.input_module_admission(&db, spare).unwrap();
        let actual = seeded_analysis(&db, &fresh, &role, spare).unwrap();
        assert_eq!(db.query_counts().analyze, 2);
        assert!(!Arc::ptr_eq(
            actual.execution_identity(),
            original.execution_identity()
        ));
        assert_eq!(actual.name, spare.name(&db).as_str());
        assert_eq!(actual.path, spare.source(&db).path(&db).as_str());
        assert_eq!(actual.source, spare.source(&db).text(&db).as_str());
        assert!(!actual.is_prelude());
        fresh.try_publish().unwrap();
        drop(request);
    }
}

#[test]
fn authentic_module_fields_are_validated_on_the_request_and_seeded_paths() {
    let canonical = include_str!("../../prelude.wzi");
    for seeded in [false, true] {
        for changed in 0..4 {
            let mut db = SalsaDatabase::default();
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
                    let replacement = input_source(&db, crate::project::PRELUDE, "\n");
                    input.set_source(&mut db).to(replacement);
                }
                _ => unreachable!(),
            }
            let stopped = CompilerRequest::new(Default::default());
            let result = if seeded {
                seeded_analysis(&db, &stopped, &role, input)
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
            fresh.input_module_admission(&db, input).unwrap();
            let restored = seeded_analysis(&db, &fresh, &role, input).unwrap();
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
    let mut db = SalsaDatabase::default();
    let first = CompilerRequest::new(Default::default());
    let input = crate::project::prelude_input(&first, &db).unwrap();
    let role = role(AnalysisPurpose::Check);
    let expected = first.analyze_in(&db, input, &role).unwrap();
    let replacement = input_source(&db, crate::project::PRELUDE, canonical);
    input.set_source(&mut db).to(replacement);
    let actual = seeded_analysis(&db, &first, &role, input).unwrap();
    assert!(actual.is_prelude());
    assert_eq!(actual.source, expected.source);
    assert!(Arc::ptr_eq(&actual, &expected));
    first.try_publish().unwrap();
    replacement.set_text(&mut db).to("\n".into());
    let stopped = CompilerRequest::new(Default::default());
    let result = seeded_analysis(&db, &stopped, &role, input);
    assert_eq!(result.err(), Some(CompilerError::Invalidated));
    assert_eq!(stopped.try_publish(), Err(CompilerError::Invalidated));
}

/// A request stopped one unit short of a cold analysis ends at the analysis's
/// ledger admission, after its publication: a resumed request replays the
/// whole published graph for each of its roles and recomputes nothing.
#[test]
fn analysis_roles_pay_published_materializations_after_a_late_stopped_request() {
    let measured_db = SalsaDatabase::default();
    let measured_input = module(&measured_db, "empty.wzi", "empty", "");
    let measured = generous_request();
    measured.analyze(&measured_db, measured_input).unwrap();
    let successful_usage = measured.control().usage();
    measured.try_publish().unwrap();

    let db = SalsaDatabase::default();
    let input = module(&db, "empty.wzi", "empty", "");
    let stopped = limited_request(successful_usage, 1, 0);
    let stopped_error = budget_error(&stopped);
    assert_eq!(
        stopped.analyze(&db, input).err(),
        Some(stopped_error.clone())
    );
    assert_eq!(stopped.try_publish(), Err(stopped_error));
    let counts = db.query_counts();
    assert_eq!(db.arena_store().counts().cache_cells, 4);
    let resumed = generous_request();
    let first = resumed
        .analyze_in(&db, input, &role(AnalysisPurpose::Check))
        .unwrap();
    let first_usage = resumed.control().usage();
    let after_retry = db.query_counts();
    assert_eq!(after_retry, counts);
    let second = resumed
        .analyze_in(&db, input, &role(AnalysisPurpose::ImportDiscovery))
        .unwrap();
    let second_role_usage = resumed.control().usage().checked_sub(first_usage).unwrap();
    assert!(Arc::ptr_eq(&first, &second));
    assert_eq!(db.query_counts(), after_retry);
    assert!(second_role_usage.checked_sub(analysis_dag()).is_some());
    assert_eq!(second_role_usage.modules, 0);
    assert_eq!(resumed.control().usage().modules, 1);
    resumed.try_publish().unwrap();
    drop(stopped);
}

#[test]
fn a_known_module_is_validated_in_constant_work_for_any_source_length() {
    let long = "w".repeat(4_096);
    for text in ["", long.as_str()] {
        let db = SalsaDatabase::default();
        let input = module(&db, "main.wzi", "main", text);
        let request = generous_request();
        let (_, handle, source) = request.admit_module_input(&db, input).unwrap();
        let known = operation::run(&db, &request, &role(AnalysisPurpose::Check), || {
            operation::seed_module(&db, input, handle, source)?;
            super::analyze(&db, input)?;
            let before = request.control().usage();
            super::analyze(&db, input)?;
            Ok(request.control().usage().checked_sub(before).unwrap())
        })
        .unwrap();
        assert_eq!(known, usage(KNOWN_PHASE_WORK, 0), "{} bytes", text.len());
    }
}

#[test]
fn a_warm_module_analysis_costs_the_same_beyond_admission_for_any_source_length() {
    let long = "w".repeat(4_096);
    for text in ["", long.as_str()] {
        let db = SalsaDatabase::default();
        let input = module(&db, "empty.wzi", "empty", text);
        let warm = generous_request();
        let role = role(AnalysisPurpose::Check);
        warm.analyze_in(&db, input, &role).unwrap();
        let before = warm.control().usage();
        warm.analyze_in(&db, input, &role).unwrap();
        let called = warm.control().usage().checked_sub(before).unwrap();
        let before = warm.control().usage();
        warm.admit_module_input(&db, input).unwrap();
        let admission = warm.control().usage().checked_sub(before).unwrap();
        // Beyond admission: the result handle's slot and retirement, the
        // binding visit, the role over "p\0empty.wzi", the module's and its
        // source's seeds (a lookup each and each map's first four slots), and
        // the known phase.
        assert_eq!(
            called.checked_sub(admission).unwrap(),
            usage(
                1 + 1 + warm_role_work("p\0empty.wzi".len() as u64) + 2 * 9 + KNOWN_PHASE_WORK,
                8 + 2 * 4 * 8
            ),
            "{} bytes",
            text.len()
        );
    }
}

#[test]
fn import_occurrences_belong_to_the_shared_lowering_not_module_naming() {
    let source =
        "import std.io as console\nimport missing as missing\nimport missing as repeated\n";
    let db = SalsaDatabase::default();
    let first = module(&db, "imports.wzi", "imports", source);
    let other_name = module_for_source(&db, first.source(&db), "renamed");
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
