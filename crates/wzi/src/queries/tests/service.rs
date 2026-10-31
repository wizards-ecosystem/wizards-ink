use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::json;

use super::*;

fn scratch(name: &str) -> PathBuf {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let root = std::env::temp_dir().join(format!(
        "wzi-service-{}-{name}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));
    std::fs::create_dir_all(&root).expect("scratch directory");
    root
}

fn write(path: &Path, source: &str) {
    std::fs::write(path, source).expect("source file");
}

#[cfg(unix)]
fn confined(root: &Path) -> Service {
    Service::within(Arc::new(
        wizc::project::ConfinedSourceRoot::open(root).expect("confined source root"),
    ))
}

#[cfg(not(target_family = "wasm"))]
#[test]
fn confined_service_owner_is_admitted_before_construction() {
    let directory = scratch("confined-service-owner");
    let root = Arc::new(
        wizc::project::ConfinedSourceRoot::open(&directory).expect("confined source root"),
    );

    let measured = CompilerRequest::new(CompilerProfile::default());
    let service = Service::within_with_request(&measured, &root).unwrap();
    let admitted = measured.usage().work;
    assert!(admitted > 0);
    assert_eq!(
        service.retirement_work_with_request(&measured).unwrap(),
        admitted
    );
    assert_eq!(measured.usage().work, 2 * admitted);
    drop(service);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: 2 * admitted,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let service = Service::within_with_request(&exact, &root).unwrap();
    assert_eq!(
        service.retirement_work_with_request(&exact).unwrap(),
        admitted
    );
    drop(service);
    assert_eq!(exact.usage().work, 2 * admitted);
    exact.try_publish().unwrap();

    let one_under = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: admitted - 1,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let references = Arc::strong_count(&root);
    let error = match Service::within_with_request(&one_under, &root) {
        Ok(_) => panic!("confined Service was constructed without its owner permit"),
        Err(error) => error,
    };
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(
        one_under.usage(),
        wizc::compiler_control::CompilerUsage::default()
    );
    assert_eq!(Arc::strong_count(&root), references);
    assert_eq!(one_under.try_publish(), Err(error));

    let cancelled = CompilerRequest::new(
        wizc::compiler_control::CompilerLimits {
            work: admitted,
            ..wizc::compiler_control::CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let service = Service::within_with_request(&cancelled, &root).unwrap();
    assert!(cancelled.cancel_handle().cancel());
    drop(service);
    assert_eq!(cancelled.usage().work, admitted);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    drop(root);
    std::fs::remove_dir_all(directory).expect("remove scratch directory");
}

#[test]
fn panicking_query_callback_invalidates_without_running_normal_cleanup() {
    let request = CompilerRequest::new(CompilerProfile::default());
    admit_scalar_collection_owner(&request).unwrap();
    admit_scalar_owner(&request).unwrap();
    let before = request.usage();
    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        prepare_query_answer(
            &request,
            QueryAnswer::Explained(vec!["code"]),
            |_| -> Result<(), QueryError> { panic!("renderer panic") },
        )
    }));
    assert!(panic.is_err());
    assert_eq!(request.usage(), before);
    assert_eq!(request.poll(), Err(CompilerError::Invalidated));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[cfg(unix)]
#[test]
fn invalid_native_module_paths_use_controlled_project_materialization() {
    use std::ffi::OsString;
    use std::os::unix::ffi::OsStringExt;

    let path = PathBuf::from(OsString::from_vec(b"bad-\xff.wzi".to_vec()));
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = path_text_with_request(&request, &path).unwrap_err();
    let CompilerError::Load(load) = &error else {
        panic!("invalid native module path did not produce a load error")
    };
    assert_eq!(load.code, "invalid-module-path");
    assert_eq!(load.path, "bad-\u{fffd}.wzi");
    assert!(load.message.contains("bad-\u{fffd}.wzi"));
    assert_eq!(request.poll(), Err(error.clone()));
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn controlled_positions_keep_current_then_reverse_workspace_selection() {
    let session = |name, path, source: &str| {
        Session::from_modules(
            vec![wizc::project::analyze_source(name, path, source.to_string()).unwrap()],
            0,
        )
        .unwrap()
    };
    let first = session(
        "first",
        "./shared.wzi",
        "// \u{e9}\u{1f600}\nfn main() {}\n",
    );
    let last = session("last", "shared.wzi", "// abcdef\nfn main() {}\n");
    let other = session("other", "other.wzi", "fn main() {}\n");
    let programs = [first.view(), last.view(), other.view()];
    let request = CompilerRequest::new(CompilerProfile::default());
    for (current, column) in [(Some(0), 6), (Some(1), 9), (Some(2), 9), (None, 9)] {
        let view = WorkspaceView {
            programs: WorkspacePrograms::Prepared(&programs),
            current,
        };
        let positions = view
            .positions_with_request(&request, "./shared.wzi")
            .unwrap()
            .unwrap();
        let (_, end) = positions.utf16_span(wizc::span::Span::new(0, 9)).unwrap();
        assert_eq!(end, wizc::api::At { line: 0, column });
        assert_eq!(
            Some(end),
            view.session_of("./shared.wzi")
                .unwrap()
                .at_utf16("./shared.wzi", 9)
                .unwrap()
        );
        positions.retire_with_request(&request).unwrap();
    }
    request.try_publish().unwrap();
}

#[test]
fn read_composition_leaves_one_publication_to_its_caller() {
    let service = Service::new();
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = service
        .read_with_request(&request, "open", &json!({ "file": "unused.wzi" }), &[])
        .unwrap_err();
    assert!(matches!(&error, QueryError::Request(_)));
    prepare_query_error(&request, error, |_| Ok(())).unwrap();
    assert!(
        service
            .read_with_request(&request, "explained", &json!({}), &[])
            .unwrap()
            .is_array()
    );
    let explained = service
        .read_with_request(&request, "explain", &json!({ "code": "unknown-name" }), &[])
        .unwrap();
    assert_eq!(explained["code"], "unknown-name");
    request.try_publish().unwrap();
    assert!(!request.cancel_handle().cancel());
    assert!(service.programs.is_empty());
}

#[test]
fn a_small_request_refuses_an_open_without_publishing_its_buffer() {
    let mut service = Service::new();
    let limits = wizc::compiler_control::CompilerLimits {
        work: 0,
        ..wizc::compiler_control::CompilerLimits::V1
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let error = service
        .open_buffer_with_request(&request, "untitled:limited", "fn main() {}".to_string())
        .unwrap_err();
    assert!(matches!(
        error,
        QueryError::Compiler(CompilerError::BudgetExceeded { .. })
    ));
    let serialized = serde_json::to_value(&error).unwrap();
    assert_eq!(serialized["code"], "compiler-budget-exceeded");
    assert_eq!(serialized["limits"]["work"], 0);
    assert!(service.buffers.is_empty());
    assert!(service.programs.is_empty());
    assert_eq!(service.current, None);
    let QueryError::Compiler(error) = error else {
        unreachable!()
    };
    assert_eq!(request.try_publish(), Err(error));
    service
        .open_buffer("untitled:limited", "fn main() {}".to_string())
        .unwrap();
    assert_eq!(service.programs.len(), 1);
}

#[test]
fn cancellation_at_catalogue_open_admission_preserves_service_capacity_and_state() {
    let root = scratch("cancelled-catalogue-open");
    let file = root.join("main.wzi");
    write(&file, "fn main() {}\n");
    let mut service = Service::new();
    let program_capacity = service.programs.capacity();
    let buffer_capacity = service.buffers.capacity();
    let request = CompilerRequest::new(CompilerProfile::default());
    let cancel = request.cancel_handle();

    let result = service.call_prepared_with_request(
        &request,
        "open",
        &json!({ "file": file }),
        &[],
        |answer| {
            assert!(matches!(answer, QueryAnswer::Files { .. }));
            assert!(cancel.cancel());
            Ok(())
        },
    );

    assert_eq!(result, Err(QueryError::Compiler(CompilerError::Cancelled)));
    assert!(service.programs.is_empty());
    assert!(service.buffers.is_empty());
    assert_eq!(service.programs.capacity(), program_capacity);
    assert_eq!(service.buffers.capacity(), buffer_capacity);
    assert_eq!(service.current, None);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

/// A service that has answered many buffers must own no more than one that
/// is open: what it retains follows the client, not the history.
#[test]
fn repeated_buffer_cycles_leave_no_program_or_buffer_behind() {
    let source = |value: usize| format!("fn main() -> Int {{ {value} }}\n");
    let mut service = Service::new();
    for round in 0..400 {
        let file = format!("untitled:cycle{}.wzi", round % 8);
        service
            .open_buffer(&file, source(round))
            .expect("the buffer opens");
        assert_eq!(service.programs.len(), 1, "round {round}");
        assert_eq!(service.buffers.len(), 1, "round {round}");
        service
            .open_buffer(&file, source(round + 1))
            .expect("the buffer changes");
        service.close(&file).expect("the buffer closes");
        assert!(service.programs.is_empty(), "round {round}");
        assert!(service.buffers.is_empty(), "round {round}");
    }
    assert_eq!(service.current, None);
}

#[test]
fn a_virtual_target_never_fabricates_a_missing_buffer() {
    let target = ProgramTarget::Virtual("untitled:missing.wzi".to_string());
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = match target.load_confined(&request, &[], None) {
        Ok(_) => panic!("a virtual document exists only while its buffer does"),
        Err(error) => error,
    };
    assert_eq!(error.code(), "missing-buffer");
    assert_eq!(request.poll(), Ok(()));
    prepare_query_error(&request, QueryError::Compiler(error), |_| Ok(())).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn a_virtual_target_loads_through_the_standalone_buffer_boundary() {
    let file = "untitled:live.wzi";
    let source = "fn main() -> Int { 42 }\n";
    let target = ProgramTarget::Virtual(file.to_string());
    let sources = [(file.to_string(), source.to_string())];
    let request = CompilerRequest::new(CompilerProfile::default());
    let session = target
        .load_confined(&request, &sources, None)
        .expect("the live buffer loads");
    assert_eq!(session.entry, 0);
    assert_eq!(session.modules[0].name, "buffer");
    assert_eq!(session.modules[0].path, file);
    assert_eq!(session.modules[0].source, source);
    request.try_publish().unwrap();
}

#[test]
fn a_shared_buffer_updates_every_program_that_imports_it() {
    let root = scratch("shared");
    let shared = root.join("shared.wzi");
    let first = root.join("first.wzi");
    let second = root.join("second.wzi");
    write(&shared, "pub fn value() -> Int { 1 }\n");
    let entry = "import shared\n\nfn main() -> Int { shared.value() }\n";
    write(&first, entry);
    write(&second, entry);

    let mut service = Service::new();
    open(&mut service, &first);
    open(&mut service, &second);
    assert_eq!(service.sessions().count(), 2);

    let edited = "pub fn value() -> Int { 2 }\n";
    service
        .call(
            "edit",
            &json!({ "file": shared.to_string_lossy(), "source": edited }),
        )
        .expect("shared edit");
    assert!(
        service
            .sessions()
            .all(|session| { session.source(&shared.to_string_lossy()).unwrap() == Some(edited) })
    );

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn editing_an_entry_rebuilds_its_import_graph_from_open_buffers() {
    let root = scratch("imports");
    let main = root.join("main.wzi");
    let extra = root.join("extra.wzi");
    write(&main, "fn main() {}\n");

    let mut service = Service::new();
    open(&mut service, &main);
    service
        .open_buffer(
            &extra.to_string_lossy(),
            "pub fn value() -> Int { 2 }\n".to_string(),
        )
        .expect("extra buffer opens");
    service
        .call(
            "edit",
            &json!({
                "file": main.to_string_lossy(),
                "source": "import extra\n\nfn main() { let _ = extra.value() }\n",
            }),
        )
        .expect("entry edit");

    let session = service
        .session_of(&main.to_string_lossy())
        .expect("entry session");
    assert!(
        session
            .index_of(&extra.to_string_lossy())
            .unwrap()
            .is_some()
    );
    assert!(
        session.diagnostics().unwrap().is_empty(),
        "{:?}",
        session.diagnostics().unwrap()
    );

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn closing_a_shared_buffer_restores_disk_in_every_program() {
    let root = scratch("close");
    let shared = root.join("shared.wzi");
    let first = root.join("first.wzi");
    let second = root.join("second.wzi");
    let saved = "pub fn value() -> Int { 1 }\n";
    write(&shared, saved);
    let entry = "import shared\n\nfn main() -> Int { shared.value() }\n";
    write(&first, entry);
    write(&second, entry);

    let mut service = Service::new();
    open(&mut service, &first);
    open(&mut service, &second);
    service
        .open_buffer(
            &shared.to_string_lossy(),
            "pub fn value() -> Int { 9 }\n".to_string(),
        )
        .expect("shared buffer opens");
    service
        .close(&shared.to_string_lossy())
        .expect("shared buffer closes");

    assert!(
        service
            .sessions()
            .all(|session| { session.source(&shared.to_string_lossy()).unwrap() == Some(saved) })
    );
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn an_open_import_survives_the_loose_entry_that_first_covered_it() {
    let root = scratch("open-import-anchor");
    let main = root.join("main.wzi");
    let imported = root.join("numbers.wzi");
    write(&imported, "pub fn value() -> Int { 1 }\n");
    write(
        &main,
        "import numbers\n\nfn main() { let _ = numbers.value() }\n",
    );

    let mut service = Service::new();
    open(&mut service, &main);
    let imported_source = "pub fn value() -> Int { 2 }\n";
    service
        .open_buffer(&imported.to_string_lossy(), imported_source.to_string())
        .expect("import buffer opens");
    assert_eq!(
        service.sessions().count(),
        2,
        "the open tab has a fallback target"
    );

    service
        .close(&main.to_string_lossy())
        .expect("entry buffer closes");
    let remaining = service
        .session_of(&imported.to_string_lossy())
        .expect("the imported tab remains queryable");
    assert_eq!(
        remaining.source(&imported.to_string_lossy()).unwrap(),
        Some(imported_source)
    );
    assert_eq!(service.sessions().count(), 1);
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn an_unsaved_project_module_appears_and_disappears_with_its_buffer() {
    let root = scratch("project-buffer");
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("source directory");
    write(&src.join("main.wzi"), "fn main() {}\n");
    let draft = src.join("draft.wzi");

    let mut service = Service::new();
    service
        .call("open", &json!({ "root": root.to_string_lossy() }))
        .expect("project opens");
    service
        .open_buffer(
            &draft.to_string_lossy(),
            "pub fn value() -> Int { 1 }\n".to_string(),
        )
        .expect("draft buffer opens");
    assert!(service.session_of(&draft.to_string_lossy()).is_some());

    service
        .close(&draft.to_string_lossy())
        .expect("draft buffer closes");
    assert!(service.session_of(&draft.to_string_lossy()).is_none());
    assert_eq!(service.sessions().count(), 1, "the project remains open");

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn project_buffer_edits_keep_the_session_query_cache() {
    let root = scratch("incremental-project");
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("source directory");
    let main = src.join("main.wzi");
    let helper = src.join("helper.wzi");
    let before = "import helper\n\nfn main() { let _ = helper.value() }\n";
    let after = "import helper\n\nfn main() { let _ = helper.value() + 1 }\n";
    write(&main, before);
    write(&helper, "pub fn value() -> Int { 1 }\n");

    let mut service = Service::new();
    service
        .call("open", &json!({ "root": root.to_string_lossy() }))
        .expect("project opens");
    let opened = service
        .session_of(&main.to_string_lossy())
        .expect("project session")
        .query_counts();

    service
        .open_buffer(&main.to_string_lossy(), before.to_string())
        .expect("no-op buffer update");
    assert_eq!(
        service
            .session_of(&main.to_string_lossy())
            .expect("project session")
            .query_counts(),
        opened
    );

    service
        .open_buffer(&main.to_string_lossy(), after.to_string())
        .expect("buffer update");
    let changed = service
        .session_of(&main.to_string_lossy())
        .expect("project session")
        .query_counts();
    assert_eq!(changed.lex - opened.lex, 1);
    assert_eq!(changed.parse - opened.parse, 1);
    assert_eq!(changed.lower - opened.lower, 1);
    assert_eq!(changed.analyze - opened.analyze, 1);
    assert_eq!(changed.check - opened.check, 1);

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn a_project_supersedes_loose_entries_it_already_contains() {
    let root = scratch("project-supersedes-loose");
    let src = root.join("src");
    std::fs::create_dir_all(&src).expect("source directory");
    let main = src.join("main.wzi");
    write(&main, "fn main() {}\n");

    let mut service = Service::new();
    open(&mut service, &main);
    assert_eq!(service.sessions().count(), 1);
    service
        .call("open", &json!({ "root": root.to_string_lossy() }))
        .expect("project opens");

    assert_eq!(
        service.sessions().count(),
        1,
        "the richer project session replaces its loose subset"
    );
    assert!(service.session_of(&main.to_string_lossy()).is_some());
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn a_failed_reload_rolls_back_the_buffer_and_the_session() {
    let root = scratch("failed-reload");
    let src = root.join("src");
    let tests = root.join("tests");
    std::fs::create_dir_all(&src).expect("source directory");
    std::fs::create_dir_all(&tests).expect("test directory");
    let main = src.join("main.wzi");
    let duplicate = tests.join("main.wzi");
    let saved = "fn main() -> Int { 1 }\n";
    write(&main, saved);

    let mut service = Service::new();
    service
        .call("open", &json!({ "root": root.to_string_lossy() }))
        .expect("project opens");
    let error = service
        .open_buffer(&duplicate.to_string_lossy(), "fn main() {}\n".to_string())
        .expect_err("duplicate module must refuse the reload");
    assert!(
        error
            .to_string()
            .contains("two files are both module `main`"),
        "{error}"
    );
    assert!(service.session_of(&duplicate.to_string_lossy()).is_none());
    assert_eq!(
        service
            .session_of(&main.to_string_lossy())
            .and_then(|session| session.source(&main.to_string_lossy()).unwrap()),
        Some(saved)
    );

    service
        .open_buffer(
            &main.to_string_lossy(),
            "fn main() -> Int { 2 }\n".to_string(),
        )
        .expect("the rejected buffer was rolled back");
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[cfg(unix)]
#[test]
fn a_confined_reload_cannot_follow_a_replaced_project_path() {
    use std::os::unix::fs::symlink;

    let confinement = scratch("confined-reload");
    let project = confinement.join("project");
    let saved_project = confinement.join("saved-project");
    let src = project.join("src");
    std::fs::create_dir_all(&src).expect("source directory");
    let main = src.join("main.wzi");
    write(&main, "fn main() {}\n");

    let outside = scratch("outside-reload");
    let outside_src = outside.join("src");
    std::fs::create_dir_all(&outside_src).expect("outside source directory");
    let secret = outside_src.join("secret.wzi");
    write(&secret, "pub fn sentinel() -> Int { 8675309 }\n");

    let mut service = confined(&confinement);
    service
        .call("open", &json!({ "root": project.to_string_lossy() }))
        .expect("project opens");

    std::fs::rename(&project, &saved_project).expect("move admitted project");
    symlink(&outside, &project).expect("replace project with outside link");
    let new_module = project.join("src/new_module.wzi");
    let error = service
        .call(
            "edit",
            &json!({
                "file": new_module.to_string_lossy(),
                "source": "pub fn value() -> Int { 1 }\n",
            }),
        )
        .expect_err("capability-relative reload refuses the outside link");
    assert!(
        error.to_string().contains("cannot read") || error.to_string().contains("outside"),
        "{error}"
    );
    assert!(service.session_of(&secret.to_string_lossy()).is_none());
    assert!(
        service
            .call("format", &json!({ "file": "secret" }))
            .expect_err("outside module was never published")
            .to_string()
            .contains("not open")
    );

    std::fs::remove_file(&project).expect("remove replacement link");
    std::fs::remove_dir_all(confinement).expect("remove confinement directory");
    std::fs::remove_dir_all(outside).expect("remove outside directory");
}

#[cfg(unix)]
#[test]
fn a_confined_service_keeps_the_root_it_opened() {
    use std::os::unix::fs::symlink;

    let parent = scratch("retained-root");
    let root = parent.join("root");
    let retained = parent.join("retained");
    std::fs::create_dir_all(&root).expect("root directory");
    write(&root.join("main.wzi"), "fn main() -> Int { 1 }\n");

    let outside = scratch("replacement-root");
    write(&outside.join("main.wzi"), "fn main() -> Int { 8675309 }\n");

    let mut service = confined(&root);
    std::fs::rename(&root, &retained).expect("rename opened root");
    symlink(&outside, &root).expect("replace named root");
    service
        .call(
            "open",
            &json!({ "file": root.join("main.wzi").to_string_lossy() }),
        )
        .expect("retained root remains readable");
    assert_eq!(
        service
            .session_of(&root.join("main.wzi").to_string_lossy())
            .and_then(|session| {
                session
                    .source(&root.join("main.wzi").to_string_lossy())
                    .unwrap()
            }),
        Some("fn main() -> Int { 1 }\n")
    );

    std::fs::remove_file(&root).expect("remove replacement link");
    std::fs::remove_dir_all(parent).expect("remove parent directory");
    std::fs::remove_dir_all(outside).expect("remove outside directory");
}

#[cfg(unix)]
#[test]
fn confined_relative_links_stay_usable_but_absolute_links_are_refused() {
    use std::os::unix::fs::symlink;

    let root = scratch("confined-links");
    let real = root.join("real");
    std::fs::create_dir_all(&real).expect("real directory");
    write(&real.join("main.wzi"), "fn main() {}\n");
    let relative = root.join("relative");
    let absolute = root.join("absolute");
    symlink("real", &relative).expect("relative in-root link");
    symlink(&real, &absolute).expect("absolute in-root link");

    let mut service = confined(&root);
    service
        .call(
            "open",
            &json!({ "file": relative.join("main.wzi").to_string_lossy() }),
        )
        .expect("relative in-root link opens");
    assert!(
        service
            .call(
                "open",
                &json!({ "file": absolute.join("main.wzi").to_string_lossy() }),
            )
            .is_err(),
        "absolute links carry ambient-root meaning and are refused"
    );

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn a_failed_loose_graph_reload_does_not_publish_a_revision() {
    let root = scratch("failed-loose-graph-reload");
    let src = root.join("src");
    let tests = root.join("tests");
    std::fs::create_dir_all(&src).expect("source directory");
    std::fs::create_dir_all(&tests).expect("test directory");
    let entry = tests.join("entry.wzi");
    let original = "fn main() {}\n";
    write(&entry, original);
    write(&src.join("extra.wzi"), "pub fn value() -> Int { 1 }\n");
    write(&tests.join("extra.wzi"), "pub fn value() -> Int { 2 }\n");

    let mut service = Service::new();
    open(&mut service, &entry);
    let before = service
        .session_of(&entry.to_string_lossy())
        .expect("loose session");
    let revision = before.revision(&entry.to_string_lossy()).unwrap();
    let counts = before.query_counts();
    let files = before.files().unwrap();
    let diagnostics = serde_json::to_value(before.diagnostics().unwrap()).expect("diagnostics");
    let rename = before
        .rename(&entry.to_string_lossy(), 3, "start")
        .expect_err("loose programs do not promise project rename");

    let error = service
        .call(
            "edit",
            &json!({
                "file": entry.to_string_lossy(),
                "source": "import extra\n\nfn main() { let _ = extra.value() }\n",
            }),
        )
        .expect_err("ambiguous import must refuse the graph reload");
    assert!(
        error
            .to_string()
            .contains("two files are both module `extra`"),
        "{error}"
    );

    let after = service
        .session_of(&entry.to_string_lossy())
        .expect("original loose session remains");
    assert_eq!(
        after.source(&entry.to_string_lossy()).unwrap(),
        Some(original)
    );
    assert_eq!(after.revision(&entry.to_string_lossy()).unwrap(), revision);
    assert_eq!(after.query_counts(), counts);
    assert_eq!(after.files().unwrap(), files);
    assert_eq!(
        serde_json::to_value(after.diagnostics().unwrap()).expect("diagnostics"),
        diagnostics
    );
    let after_rename = after
        .rename(&entry.to_string_lossy(), 3, "start")
        .expect_err("rename contract remains unchanged");
    let (wizc::api::RenameError::Rejected(rename), wizc::api::RenameError::Rejected(after_rename)) =
        (rename, after_rename)
    else {
        panic!("both rename refusals remain semantic");
    };
    assert_eq!(after_rename.code, rename.code);
    assert_eq!(after_rename.message, rename.message);

    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn authority_transition_preserves_service_state_on_callback_failure_and_cancellation() {
    let before = "pub fn answer() -> Int { 1 }\n";
    let file = crate::serve::tests::scratch("query_authority_transition.wzi", before);
    let params = json!({"file":file,"source":"pub fn answer() -> Int { 2 }\n","expectedRevision":0,"beforeLine":0,"beforeColumn":7,"afterLine":0,"afterColumn":7});
    let mut service = Service::new();
    service.call("open", &json!({"file":file})).unwrap();
    let current = service.current;
    let buffers = service.buffers.clone();
    let retained = service.programs[0].session.retained();
    for failure in ["ordinary", "cancel", "allocation", "panic"] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let callback = std::panic::AssertUnwindSafe(|| {
            service.call_prepared_with_request(
                &request,
                "authorityTransition",
                &params,
                &[],
                |_| match failure {
                    "ordinary" => Err(QueryError::Request("serialization refused".into())),
                    "cancel" => {
                        request.cancel_handle().cancel();
                        Ok(())
                    }
                    "allocation" => Err(request.fail(CompilerError::AllocationFailed).into()),
                    _ => panic!("serializer panic"),
                },
            )
        });
        let result = std::panic::catch_unwind(callback);
        match failure {
            "panic" => assert!(result.is_err()),
            "cancel" => assert_eq!(
                result.unwrap(),
                Err(QueryError::Compiler(CompilerError::Cancelled))
            ),
            "allocation" => assert_eq!(
                result.unwrap(),
                Err(QueryError::Compiler(CompilerError::AllocationFailed))
            ),
            _ => assert!(matches!(result.unwrap(), Err(QueryError::Request(_)))),
        }
        assert_eq!(service.current, current);
        assert_eq!(service.buffers, buffers);
        let session = &service.programs[0].session;
        assert_eq!(session.revision(&file).unwrap(), Some(0));
        assert_eq!(session.source(&file).unwrap(), Some(before));
        assert_eq!(session.retained().semantic, retained.semantic);
        assert!(service.call("effects", &json!({})).unwrap().is_array());
    }
    assert_eq!(
        service.call("authorityTransition", &params).unwrap()["overall"],
        "noChange"
    );
    let mut extra = params.clone();
    extra["ignored"] = json!(true);
    assert!(
        service
            .call("authorityTransition", &extra)
            .unwrap_err()
            .to_string()
            .contains("no `ignored` parameter")
    );
    let mut absent = params;
    absent.as_object_mut().unwrap().remove("expectedRevision");
    assert!(
        service
            .call("authorityTransition", &absent)
            .unwrap_err()
            .to_string()
            .contains("needs `expectedRevision`")
    );
}
