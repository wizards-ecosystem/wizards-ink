use super::*;

use crate::compiler_control::{CompilerLimits, CompilerProfile, CompilerUsage};
use crate::db::QueryCounts;

const CANDIDATE_ORIGINAL: &str =
    "fn unrelated() -> Int { 41 }\nfn main() { let _: Int = unrelated() }\n";
const CANDIDATE_CHANGED: &str =
    "fn unrelated() -> Int { 42 }\nfn main() { let _: Int = unrelated() }\n";

fn check_role(root: &str) -> AnalysisRole {
    let request = CompilerRequest::new(CompilerProfile::default());
    let role = project::check_role_with_request(&request, root).unwrap();
    request.try_publish().unwrap();
    role
}

fn temporary_modules() -> Vec<ModuleData> {
    vec![
        project::analyze_source("a", "a.wzi", "fn a() {}\n".to_string()).unwrap(),
        project::analyze_source("b", "b.wzi", "fn b() {}\n".to_string()).unwrap(),
    ]
}

fn cancel_second_temporary_analysis(
    request: &CompilerRequest,
    calls: &std::cell::Cell<usize>,
    second_entry_work: &std::cell::Cell<u64>,
) -> Result<Vec<ModuleData>, CompilerError> {
    analyze_temporary_modules(
        request,
        temporary_modules(),
        &mut |name, path, source, _prelude| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                second_entry_work.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(CompilerError::Cancelled);
            }
            project::analyze_source(name, path, source)
        },
    )
}

fn duplicate_project_sources() -> (std::path::PathBuf, Vec<(String, String)>) {
    let root = std::path::PathBuf::from("recoverable-load-retirement-fixture");
    let source = "fn source_value() {}\n".to_string();
    (
        root.clone(),
        vec![
            (
                root.join("src").join("shared.wzi").display().to_string(),
                source.clone(),
            ),
            (
                root.join("tests").join("shared.wzi").display().to_string(),
                source,
            ),
        ],
    )
}

fn exact_limits(usage: CompilerUsage) -> CompilerLimits {
    CompilerLimits {
        source_bytes: usage.operation_source_bytes,
        operation_source_bytes: usage.operation_source_bytes,
        modules: usage.modules,
        import_edges: usage.import_edges,
        program_targets: usage.program_targets,
        work: usage.work,
        storage: usage.storage,
        diagnostics: usage.diagnostics,
        answer_bytes: usage.answer_bytes,
    }
}

fn recoverable_duplicate(
    request: &CompilerRequest,
    root: &std::path::Path,
    sources: &[(String, String)],
) -> CompilerError {
    Session::open_project_recoverable_from_sources_with_request(request, root, sources)
        .expect_err("duplicate project is refused")
}

fn prepare_load_warning(
    request: &CompilerRequest,
    error: &CompilerError,
) -> Result<String, CompilerError> {
    let warning = request.format_text(format_args!("workspace was not loaded: {error}"))?;
    request.prepare_text(&warning)
}

fn candidate_session(source: &str) -> Session {
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = Session::from_buffer_with_request(&request, "main.wzi", source).unwrap();
    request.try_publish().unwrap();
    session
}

fn candidate_input(
    request: &CompilerRequest,
    index: usize,
    module: &ModuleData,
) -> Result<Option<CandidateModule>, CompilerError> {
    if index != 0 {
        return Ok(None);
    }
    Ok(Some(CandidateModule {
        name: copy_temporary_text(request.control(), &module.name)?,
        path: copy_temporary_text(request.control(), &module.path)?,
        source: copy_temporary_text(request.control(), CANDIDATE_CHANGED)?,
    }))
}

#[test]
fn refused_loader_inputs_do_not_register_files_or_start_queries() {
    for limits in [
        CompilerLimits {
            source_bytes: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            operation_source_bytes: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            modules: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        },
        CompilerLimits {
            storage: 0,
            ..CompilerLimits::V1
        },
    ] {
        let request = CompilerRequest::new(limits.validate().unwrap());
        let mut inputs = DatabaseModules::new(check_role("a.wzi"));
        let error = inputs
            .analyze(
                &request,
                "a",
                "./a.wzi",
                "\n".to_string(),
                ModuleOrigin::Program,
            )
            .expect_err("input admission refused");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(inputs.files.is_empty());
        assert_eq!(inputs.db.query_counts(), QueryCounts::default());
        assert_eq!(request.try_publish(), Err(error));

        let fresh = CompilerRequest::new(CompilerProfile::default());
        let mut inputs = DatabaseModules::new(check_role("a.wzi"));
        let module = inputs
            .analyze(
                &fresh,
                "a",
                "./a.wzi",
                "\n".to_string(),
                ModuleOrigin::Program,
            )
            .unwrap();
        assert_eq!(inputs.files.len(), 1);
        assert_eq!(module.name, "a");
        assert_eq!(module.path, "./a.wzi");
        assert_eq!(module.source, "\n");
        assert!(!module.is_prelude());
        assert_eq!(
            inputs.db.query_counts(),
            QueryCounts {
                lex: 1,
                parse: 1,
                lower: 1,
                analyze: 1,
                check: 0
            }
        );
        drop(inputs);
        fresh.try_publish().unwrap();
    }
}

#[test]
fn exact_loader_source_admission_allows_empty_and_one_byte_sources() {
    for source in ["", "\n"] {
        let bytes = source.len() as u64;
        let request = CompilerRequest::new(
            CompilerLimits {
                source_bytes: bytes,
                operation_source_bytes: bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let mut inputs = DatabaseModules::new(check_role("a.wzi"));
        let module = inputs
            .analyze(
                &request,
                "a",
                "a.wzi",
                source.to_string(),
                ModuleOrigin::Program,
            )
            .unwrap();
        assert_eq!(module.source, source);
        assert_eq!(request.control().usage().operation_source_bytes, bytes);
        assert_eq!(request.control().usage().modules, 1);
        assert_eq!(inputs.files.len(), 1);
        drop(inputs);
        request.try_publish().unwrap();
    }
}

#[test]
fn temporary_session_modules_precharge_partial_owner_retirement() {
    let measured = CompilerRequest::new(CompilerProfile::default());
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_temporary_analysis(&measured, &calls, &boundary),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(calls.get(), 2);
    let boundary = boundary.get();
    assert!(boundary > project::MODULE_DATA_RETIREMENT_WORK);
    assert_eq!(measured.usage().work, boundary);
    assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: boundary,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let exact_boundary = std::cell::Cell::new(0);
    assert!(matches!(
        cancel_second_temporary_analysis(&exact, &calls, &exact_boundary),
        Err(CompilerError::Cancelled)
    ));
    assert_eq!(calls.get(), 2);
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage().work, boundary);
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: boundary - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let refused_boundary = std::cell::Cell::new(0);
    let Err(error) = cancel_second_temporary_analysis(&one_under, &calls, &refused_boundary) else {
        panic!("second temporary module did not require its retirement permit")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 1);
    assert_eq!(refused_boundary.get(), 0);
    assert_eq!(
        one_under.usage().work,
        boundary - project::MODULE_DATA_RETIREMENT_WORK
    );
    assert_eq!(one_under.try_publish(), Err(error));

    let no_shell = CompilerRequest::new(
        CompilerLimits {
            work: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    let Err(error) = cancel_second_temporary_analysis(&no_shell, &calls, &boundary) else {
        panic!("temporary module collection did not require its retirement permit")
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(calls.get(), 0);
    assert_eq!(boundary.get(), 0);
    assert_eq!(no_shell.usage(), CompilerUsage::default());
    assert_eq!(no_shell.try_publish(), Err(error));
}

#[test]
fn standalone_buffer_preserves_source_and_selects_its_module_name() {
    for (file, expected_name) in [
        ("untitled:editor.wzi", "buffer"),
        ("workspace/editor.wzi", "editor"),
        ("", "buffer"),
    ] {
        let source = "fn main() -> Int { 42 }\n";
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = Session::from_buffer_with_request(&request, file, source).unwrap();
        assert_eq!(session.entry, 0);
        assert_eq!(session.modules[0].name, expected_name);
        assert_eq!(session.modules[0].path, file);
        assert_eq!(session.modules[0].source, source);
        assert_eq!(
            session
                .modules
                .iter()
                .filter(|module| module.is_prelude())
                .count(),
            1
        );
        request.try_publish().unwrap();
    }
}

#[test]
fn standalone_buffer_filename_scan_has_an_exact_work_boundary() {
    let file = "workspace/editor.wzi";
    let measured = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        buffer_module_name_with_request(&measured, file).unwrap(),
        "editor"
    );
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert_eq!(usage.storage, 0);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        CompilerLimits {
            work: usage.work,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    assert_eq!(
        buffer_module_name_with_request(&exact, file).unwrap(),
        "editor"
    );
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        CompilerLimits {
            work: usage.work - 1,
            storage: 0,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let error = buffer_module_name_with_request(&one_under, file).unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(one_under.usage().storage, 0);
    assert_eq!(one_under.poll(), Err(error.clone()));
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn standalone_buffer_has_exact_success_and_one_under_boundaries() {
    let file = "untitled:exact.wzi";
    let source = "fn main() -> Int { 42 }\n";
    let measured = CompilerRequest::new(CompilerProfile::default());
    let measured_session = Session::from_buffer_with_request(&measured, file, source).unwrap();
    assert_eq!(measured_session.modules[0].name, "buffer");
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(usage).validate().unwrap());
    let exact_session = Session::from_buffer_with_request(&exact, file, source).unwrap();
    assert_eq!(exact_session.modules[0].name, "buffer");
    assert_eq!(exact_session.modules[0].source, source);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for limits in [
        CompilerLimits {
            work: usage.work - 1,
            ..exact_limits(usage)
        },
        CompilerLimits {
            storage: usage.storage - 1,
            ..exact_limits(usage)
        },
    ] {
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let Err(error) = Session::from_buffer_with_request(&refused, file, source) else {
            panic!("one-under standalone buffer limits were accepted")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.poll(), Err(error.clone()));
        assert_eq!(refused.try_publish(), Err(error));
    }
}

#[test]
fn standalone_buffer_cancellation_after_analysis_uses_prepaid_owner_retirement() {
    let request = CompilerRequest::new(CompilerProfile::default());
    let boundary = std::cell::Cell::new(CompilerUsage::default());
    let result = assemble_buffer_with_analyzer(
        &request,
        "untitled:cancelled.wzi",
        "fn main() {}\n",
        |request, db, name, file, source| {
            let module = project::analyze_source_with_request(request, db, name, file, source)?;
            boundary.set(request.usage());
            assert!(request.cancel_handle().cancel());
            Ok(module)
        },
    );
    let Err(error) = result else {
        panic!("cancelled standalone buffer was assembled")
    };
    assert_eq!(error, CompilerError::Cancelled);
    assert_eq!(request.usage(), boundary.get());
    assert_eq!(request.poll(), Err(CompilerError::Cancelled));
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn recoverable_duplicate_project_retirement_has_exact_abnormal_boundaries() {
    let (root, sources) = duplicate_project_sources();
    let unchanged = sources.clone();

    let measured = CompilerRequest::new(CompilerProfile::default());
    let measured_error = recoverable_duplicate(&measured, &root, &sources);
    let CompilerError::Load(load) = &measured_error else {
        panic!("duplicate is a load error: {measured_error:?}")
    };
    assert_eq!(load.code, "duplicate-module");
    let load_usage = measured.usage();
    let measured_warning = prepare_load_warning(&measured, &measured_error).unwrap();
    assert!(measured_warning.contains("two files are both module `shared`"));
    let full_usage = measured.usage();
    assert!(full_usage.work > load_usage.work);
    assert!(full_usage.answer_bytes > load_usage.answer_bytes);
    assert_eq!(sources, unchanged);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(exact_limits(full_usage).validate().unwrap());
    let exact_error = recoverable_duplicate(&exact, &root, &sources);
    assert_eq!(exact_error, measured_error);
    assert_eq!(
        prepare_load_warning(&exact, &exact_error).unwrap(),
        measured_warning
    );
    assert_eq!(exact.usage(), full_usage);
    assert_eq!(sources, unchanged);
    exact.try_publish().unwrap();

    let refused = CompilerRequest::new(
        CompilerLimits {
            work: load_usage.work - 1,
            answer_bytes: CompilerLimits::V1.answer_bytes,
            ..exact_limits(load_usage)
        }
        .validate()
        .unwrap(),
    );
    let refused_error = recoverable_duplicate(&refused, &root, &sources);
    assert!(matches!(
        refused_error,
        CompilerError::BudgetExceeded { .. }
    ));
    assert_eq!(
        refused.usage().work,
        load_usage.work - project::MODULE_DATA_RETIREMENT_WORK
    );
    assert_eq!(sources, unchanged);
    assert_eq!(refused.poll(), Err(refused_error.clone()));
    assert_eq!(refused.try_publish(), Err(refused_error));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        recoverable_duplicate(&cancelled, &root, &sources),
        CompilerError::Cancelled
    );
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(sources, unchanged);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let terminal = CompilerRequest::new(CompilerProfile::default());
    let terminal_error =
        Session::open_project_from_sources_with_request(&terminal, &root, &sources)
            .expect_err("ordinary duplicate is refused");
    assert!(matches!(terminal_error, CompilerError::Load(_)));
    assert_eq!(sources, unchanged);
    assert_eq!(terminal.try_publish(), Err(terminal_error));
}

#[test]
fn assembly_preserves_order_entry_prelude_and_bound_queries() {
    let modules = vec![
        project::analyze_source("values", "./values.wzi", String::new()).unwrap(),
        project::analyze_source("main", "./main.wzi", "fn main() {}\n".to_string()).unwrap(),
    ];
    let modules = project::with_prelude(modules).unwrap();
    let expected = modules
        .iter()
        .map(|module| {
            (
                module.name.clone(),
                module.path.clone(),
                module.is_prelude(),
            )
        })
        .collect::<Vec<_>>();
    let request = CompilerRequest::new(CompilerProfile::default());
    let mut session = Session::from_modules_with_request(&request, modules, 1).unwrap();
    assert_eq!(session.entry, 1);
    assert_eq!(session.role, check_role("./main.wzi"));
    assert_eq!(session.modules.len(), 3);
    assert_eq!(
        session
            .modules
            .iter()
            .filter(|module| module.is_prelude())
            .count(),
        1
    );
    assert_eq!(
        session
            .modules
            .iter()
            .map(|module| (
                module.name.clone(),
                module.path.clone(),
                module.is_prelude()
            ))
            .collect::<Vec<_>>(),
        expected
    );
    assert!(session.revisions.iter().all(|revision| *revision == 0));
    let counts = session.query_counts();
    assert_eq!(
        counts,
        QueryCounts {
            lex: 3,
            parse: 3,
            lower: 3,
            analyze: 3,
            check: 1
        }
    );
    let bound = session.checked.execution_modules().expect("bound session");
    for (module, checked) in session.modules.iter().zip(bound) {
        assert_eq!(module.path, checked.path);
        assert_eq!(module.source, checked.source);
        assert!(Arc::ptr_eq(
            module.execution_identity(),
            &checked.assembly.upgrade().expect("live module assembly")
        ));
    }
    request.try_publish().unwrap();
    assert!(
        session
            .edit("./main.wzi", "fn main() {}\n".to_string())
            .unwrap()
    );
    assert_eq!(session.query_counts(), counts);
    assert!(session.revisions.iter().all(|revision| *revision == 0));
}

#[test]
fn isolated_same_database_candidate_reuses_semantics_and_releases_its_owners() {
    let session = candidate_session(CANDIDATE_ORIGINAL);
    let fresh = candidate_session(CANDIDATE_CHANGED);
    let checked = Arc::clone(&session.checked);
    let files = session.module_files.clone();
    let revisions = session.revisions.clone();
    let before = session.semantic_query_counts();
    let request = CompilerRequest::new(CompilerProfile::default());
    let published = session.inference_results_with_request(&request).unwrap();
    let weak = session
        .with_candidate(
            &request,
            &session.role,
            session.entry,
            |index, module| candidate_input(&request, index, module),
            |view| -> Result<_, CompilerError> {
                assert_eq!(view.checked().module_tables, fresh.checked.module_tables);
                assert_eq!(view.modules[0].source, CANDIDATE_CHANGED);
                Ok(Arc::downgrade(view.modules[0].execution_identity()))
            },
        )
        .unwrap();
    assert_eq!(
        session.semantic_query_counts().inference_executions - before.inference_executions,
        1
    );
    assert!(session.semantic_query_counts().inference_reuses > before.inference_reuses);
    let current = session.inference_results_with_request(&request).unwrap();
    assert_eq!(published.len(), current.len());
    for (before, after) in published.iter().zip(&current) {
        assert_eq!(before.identity, after.identity);
    }
    drop((published, current));
    assert!(Arc::ptr_eq(&session.checked, &checked));
    assert_eq!(session.module_files, files);
    assert_eq!(session.revisions, revisions);
    assert!(!session.versions.has_spare());
    assert!(weak.upgrade().is_none());
    request.try_publish().unwrap();
    drop(request);
    assert!(weak.upgrade().is_none());
}

#[test]
fn isolated_candidate_normal_retirement_covers_success_and_recoverable_answer_failure() {
    for fail in [false, true] {
        let session = candidate_session(CANDIDATE_ORIGINAL);
        let request = CompilerRequest::new(CompilerProfile::default());
        let at_answer = std::cell::Cell::new(0);
        let result: Result<(), CompilerError> = session.with_candidate(
            &request,
            &session.role,
            session.entry,
            |index, module| candidate_input(&request, index, module),
            |_| {
                at_answer.set(request.usage().work);
                if fail {
                    Err(CompilerError::Invalidated)
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(result.is_err(), fail);
        assert!(request.usage().work > at_answer.get() + 7);
        request.try_publish().unwrap();
        assert_eq!(session.modules[0].source, CANDIDATE_ORIGINAL);
        assert!(!session.versions.has_spare());
    }
}

#[test]
fn isolated_candidate_answer_cancellation_and_panic_preserve_the_published_session() {
    for panic in [false, true] {
        let session = candidate_session(CANDIDATE_ORIGINAL);
        let checked = Arc::clone(&session.checked);
        let request = CompilerRequest::new(CompilerProfile::default());
        let boundary = std::cell::Cell::new(CompilerUsage::default());
        let candidate_identity = std::cell::RefCell::new(None);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            session.with_candidate(
                &request,
                &session.role,
                session.entry,
                |index, module| candidate_input(&request, index, module),
                |view| -> Result<(), CompilerError> {
                    *candidate_identity.borrow_mut() =
                        Some(Arc::downgrade(view.modules[0].execution_identity()));
                    boundary.set(request.usage());
                    if panic {
                        panic!("candidate answer boundary");
                    }
                    request.cancel_handle().cancel();
                    Ok(())
                },
            )
        }));
        if panic {
            assert!(result.is_err());
        } else {
            assert_eq!(result.unwrap(), Err(CompilerError::Cancelled));
        }
        assert_eq!(request.usage(), boundary.get());
        assert!(Arc::ptr_eq(&session.checked, &checked));
        assert_eq!(session.modules[0].source, CANDIDATE_ORIGINAL);
        assert!(!session.versions.has_spare());
        assert!(
            candidate_identity
                .borrow()
                .as_ref()
                .expect("the candidate reached its answer")
                .upgrade()
                .is_none()
        );
    }
}

#[test]
fn isolated_candidate_has_exact_cold_budgets_and_preparation_failure_boundaries() {
    let measure = |session: &Session, request: &CompilerRequest| {
        session.with_candidate(
            request,
            &session.role,
            session.entry,
            |index, module| candidate_input(request, index, module),
            |_| -> Result<(), CompilerError> { Ok(()) },
        )
    };
    let session = candidate_session(CANDIDATE_ORIGINAL);
    let request = CompilerRequest::new(CompilerProfile::default());
    measure(&session, &request).unwrap();
    let usage = request.usage();
    for dimension in 0..3 {
        let session = candidate_session(CANDIDATE_ORIGINAL);
        let original = Arc::clone(&session.checked);
        let mut limits = exact_limits(usage);
        if dimension == 1 {
            limits.work -= 1;
        }
        if dimension == 2 {
            limits.storage -= 1;
        }
        let request = CompilerRequest::new(limits.validate().unwrap());
        assert_eq!(measure(&session, &request).is_ok(), dimension == 0);
        assert!(Arc::ptr_eq(&original, &session.checked));
        assert!(!session.versions.has_spare());
    }
    for mode in 0..3 {
        let session = candidate_session(CANDIDATE_ORIGINAL);
        let original = Arc::clone(&session.checked);
        let request = CompilerRequest::new(CompilerProfile::default());
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            session.with_candidate(
                &request,
                &session.role,
                session.entry,
                |index, module| {
                    if index == 1 {
                        if mode == 2 {
                            panic!("candidate input boundary");
                        }
                        if mode == 1 {
                            request.cancel_handle().cancel();
                            request.poll()?;
                        }
                        return Err(CompilerError::Invalidated);
                    }
                    candidate_input(&request, index, module)
                },
                |_| -> Result<(), CompilerError> { panic!("answer must not run") },
            )
        }));
        if mode == 2 {
            assert!(result.is_err());
        } else {
            assert!(result.unwrap().is_err());
        }
        assert!(Arc::ptr_eq(&original, &session.checked));
        assert!(!session.versions.has_spare());
    }
}
