use super::*;

use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};

use wizc::api::Session;
use wizc::compiler_control::CompilerProfile;

const SAVED: &str = "pub fn value() -> Int { 1 }\n";
const EDITED: &str = "pub fn value() -> Int { 9 }\n";

struct Workspace {
    root: PathBuf,
    shared: String,
    service: Service,
}

impl Workspace {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "wzi-atomic-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("scratch directory");
        let shared = root.join("shared.wzi");
        std::fs::write(&shared, SAVED).expect("shared source");
        let mut service = Service::new();
        for file in ["first.wzi", "second.wzi"] {
            let path = root.join(file);
            std::fs::write(
                &path,
                "import shared\nfn main() { let _: Int = shared.value() }\n",
            )
            .expect("entry source");
            service
                .call("open", &serde_json::json!({"file": path}))
                .expect("open entry");
        }
        Self {
            root,
            shared: shared.to_string_lossy().into_owned(),
            service,
        }
    }
}

impl Drop for Workspace {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.root).expect("remove owned scratch directory");
    }
}

struct Published {
    buffers: Vec<(String, String)>,
    buffer_capacity: usize,
    current: Option<usize>,
    program_capacity: usize,
    targets: Vec<ProgramTarget>,
    checked: Vec<Arc<wizc::check::Checked>>,
    sources: Vec<Vec<(String, String, Option<u64>)>>,
}

impl Published {
    fn capture(service: &Service) -> Self {
        Self {
            buffers: service.buffers.clone(),
            buffer_capacity: service.buffers.capacity(),
            current: service.current,
            program_capacity: service.programs.capacity(),
            targets: service
                .programs
                .iter()
                .map(|program| program.target.clone())
                .collect(),
            checked: service
                .sessions()
                .map(|session| Arc::clone(&session.checked))
                .collect(),
            sources: service
                .sessions()
                .map(|session| {
                    session
                        .files()
                        .unwrap()
                        .into_iter()
                        .map(|file| {
                            let source = session
                                .source(&file)
                                .unwrap()
                                .expect("published source")
                                .to_string();
                            let revision = session.revision(&file).unwrap();
                            (file, source, revision)
                        })
                        .collect()
                })
                .collect(),
        }
    }

    fn assert_unchanged(&self, service: &Service) {
        assert_eq!(service.buffers, self.buffers);
        assert_eq!(service.buffers.capacity(), self.buffer_capacity);
        assert_eq!(service.current, self.current);
        assert_eq!(service.programs.capacity(), self.program_capacity);
        assert_eq!(service.programs.len(), self.targets.len());
        for (index, program) in service.programs.iter().enumerate() {
            assert!(program.target.same_as(&self.targets[index]));
            assert!(Arc::ptr_eq(&program.session.checked, &self.checked[index]));
            for (file, source, revision) in &self.sources[index] {
                assert_eq!(program.session.source(file).unwrap(), Some(source.as_str()));
                assert_eq!(program.session.revision(file).unwrap(), *revision);
            }
            assert_eq!(
                program.session.files().unwrap().len(),
                self.sources[index].len()
            );
        }
    }
}

fn assert_fresh(service: &Service) {
    for program in &service.programs {
        let request = CompilerRequest::new(CompilerProfile::default());
        let fresh = program
            .target
            .load_confined(&request, &service.buffers, service.root.as_deref())
            .expect("fresh target");
        request.try_publish().unwrap();
        assert_eq!(program.session.files().unwrap(), fresh.files().unwrap());
        assert_eq!(
            program.session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        assert_eq!(
            program.session.diagnostics().unwrap(),
            fresh.diagnostics().unwrap()
        );
        assert_eq!(
            program.session.checked.effects().fns,
            fresh.checked.effects().fns
        );
        for file in fresh.files().unwrap() {
            assert_eq!(
                program.session.source(&file).unwrap(),
                fresh.source(&file).unwrap()
            );
        }
    }
}

fn two_program_buffer_service() -> Service {
    const FILE: &str = "untitled:partial-owner";
    let session = |target: &str| {
        let module = wizc::project::analyze_source("buffer", FILE, SAVED.to_string()).unwrap();
        OpenProgram {
            target: ProgramTarget::Virtual(target.to_string()),
            session: Session::from_modules(vec![module], 0).unwrap(),
        }
    };
    Service {
        programs: vec![session("untitled:first"), session("untitled:second")],
        buffers: vec![(FILE.to_string(), SAVED.to_string())],
        current: Some(1),
        root: None,
        ..Service::new()
    }
}

fn cancel_second_prepared_program(
    service: &mut Service,
    request: &CompilerRequest,
    calls: &std::cell::Cell<usize>,
    boundary: &std::cell::Cell<u64>,
) -> Result<(), QueryError> {
    service.change_buffer_with_admission(
        request,
        BufferChange::Edit {
            file: "untitled:partial-owner",
            source: EDITED,
        },
        |_| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                boundary.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(QueryError::Compiler(CompilerError::Cancelled));
            }
            Ok(())
        },
        |_| Ok(()),
    )
}

#[test]
fn partial_prepared_program_collection_has_exact_cancellation_boundaries() {
    use wizc::compiler_control::CompilerLimits;

    let mut measured_service = two_program_buffer_service();
    let before = Published::capture(&measured_service);
    let measured = CompilerRequest::new(CompilerProfile::default());
    let calls = std::cell::Cell::new(0);
    let boundary = std::cell::Cell::new(0);
    assert_eq!(
        cancel_second_prepared_program(&mut measured_service, &measured, &calls, &boundary),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(calls.get(), 2);
    let boundary = boundary.get();
    assert!(boundary > 0);
    assert_eq!(measured.usage().work, boundary);
    before.assert_unchanged(&measured_service);
    assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

    let mut exact_service = two_program_buffer_service();
    let before = Published::capture(&exact_service);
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
    assert_eq!(
        cancel_second_prepared_program(&mut exact_service, &exact, &calls, &exact_boundary),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(calls.get(), 2);
    assert_eq!(exact_boundary.get(), boundary);
    assert_eq!(exact.usage().work, boundary);
    before.assert_unchanged(&exact_service);
    assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

    let mut refused_service = two_program_buffer_service();
    let before = Published::capture(&refused_service);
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
    let error =
        cancel_second_prepared_program(&mut refused_service, &one_under, &calls, &refused_boundary)
            .unwrap_err();
    assert!(matches!(
        error,
        QueryError::Compiler(CompilerError::BudgetExceeded { .. })
    ));
    assert!(calls.get() < 2);
    assert_eq!(refused_boundary.get(), 0);
    assert_eq!(one_under.usage().work, boundary - 1);
    before.assert_unchanged(&refused_service);
    let QueryError::Compiler(error) = error else {
        unreachable!()
    };
    assert_eq!(one_under.try_publish(), Err(error));
}

#[test]
fn cancellation_while_preparing_the_response_preserves_every_program_and_anchor() {
    let mut workspace = Workspace::new();
    let file = workspace.shared.clone();
    let service = &mut workspace.service;
    let before = Published::capture(service);
    let counts = service
        .sessions()
        .map(Session::query_counts)
        .collect::<Vec<_>>();
    let request = CompilerRequest::new(CompilerProfile::default());
    let cancel = request.cancel_handle();
    let response = service.open_buffer_prepared_with_request(&request, &file, EDITED, || {
        assert!(cancel.cancel());
        Ok(serde_json::json!({ "ok": true }))
    });
    assert_eq!(
        response,
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    before.assert_unchanged(service);
    for (program, count) in service.programs.iter().zip(counts) {
        assert!(program.session.query_counts().check > count.check);
    }
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    service
        .open_buffer(&file, EDITED)
        .expect("fresh request succeeds");
    assert_eq!(service.programs.len(), before.targets.len() + 1);
    assert_fresh(service);
}

#[test]
fn service_edit_has_exact_request_boundaries() {
    use wizc::compiler_control::{CompilerLimits, CompilerUsage};

    const FILE: &str = "untitled:service-edit-boundary";
    let service = || {
        let mut service = Service::new();
        service.open_buffer(FILE, SAVED).expect("initial buffer");
        service
    };
    let run = |service: &mut Service, request: &CompilerRequest| {
        service.open_buffer_prepared_with_request(request, FILE, EDITED, || Ok(()))
    };

    let mut baseline = service();
    let request = CompilerRequest::new(CompilerProfile::default());
    run(&mut baseline, &request).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(
        baseline.session_of(FILE).unwrap().source(FILE).unwrap(),
        Some(EDITED)
    );

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let mut exact = service();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    run(&mut exact, &request).unwrap();
    assert_eq!(request.usage(), usage);
    assert_eq!(
        exact.session_of(FILE).unwrap().source(FILE).unwrap(),
        Some(EDITED)
    );

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let mut refused = service();
        let before = Published::capture(&refused);
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&mut refused, &request).expect_err("edit must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        before.assert_unchanged(&refused);
        assert_eq!(
            run(&mut refused, &request).expect_err("failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let mut cancelled = service();
    let before = Published::capture(&cancelled);
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    assert!(request.cancel_handle().cancel());
    assert_eq!(
        run(&mut cancelled, &request),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    before.assert_unchanged(&cancelled);
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn inserted_buffer_has_exact_request_boundaries() {
    use wizc::compiler_control::CompilerLimits;

    const EXISTING: &str = "untitled:existing-buffer-boundary";
    const FILE: &str = "untitled:inserted-buffer-boundary";
    let service = || {
        let mut service = Service::new();
        service
            .open_buffer(EXISTING, "fn existing() {}\n")
            .expect("existing buffer");
        service
    };
    let run = |service: &mut Service, request: &CompilerRequest| {
        service.open_buffer_prepared_with_request(request, FILE, SAVED, || Ok(()))
    };
    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };

    let mut baseline = service();
    let request = CompilerRequest::new(CompilerProfile::default());
    run(&mut baseline, &request).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(baseline.programs.len(), 2);
    assert_eq!(baseline.buffers[1], (FILE.to_string(), SAVED.to_string()));

    let mut exact = service();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    run(&mut exact, &request).unwrap();
    assert_eq!(request.usage(), usage);
    assert_eq!(exact.programs.len(), 2);
    assert_eq!(exact.buffers[1], (FILE.to_string(), SAVED.to_string()));

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let mut refused = service();
        let before = Published::capture(&refused);
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&mut refused, &request).expect_err("open must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        before.assert_unchanged(&refused);
        assert_eq!(
            run(&mut refused, &request).expect_err("failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }
}

#[test]
fn a_later_declined_preparation_restores_the_buffer_and_every_program() {
    for already_buffered in [false, true] {
        let mut workspace = Workspace::new();
        let file = workspace.shared.clone();
        let service = &mut workspace.service;
        service
            .open_buffer("untitled:before", "fn before() {}\n")
            .expect("unrelated buffer");
        if already_buffered {
            service
                .change_buffer(BufferChange::Edit {
                    file: &file,
                    source: SAVED,
                })
                .expect("unchanged buffer");
        }
        service
            .open_buffer("untitled:after", "fn after() {}\n")
            .expect("unrelated buffer");
        let before = Published::capture(service);
        let counts = service
            .sessions()
            .map(Session::query_counts)
            .collect::<Vec<_>>();
        let mut admitted = Vec::new();
        let result = service.change_buffer_with(
            BufferChange::Edit {
                file: &file,
                source: EDITED,
            },
            |index| {
                admitted.push(index);
                if index == 1 {
                    Err("later preparation declined".to_string())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(
            result,
            Err(QueryError::Request(
                "later preparation declined".to_string()
            ))
        );
        assert_eq!(admitted, vec![0, 1]);
        before.assert_unchanged(service);
        assert!(service.programs[0].session.query_counts().check > counts[0].check);
        assert_eq!(service.programs[1].session.query_counts(), counts[1]);
        service
            .change_buffer(BufferChange::Edit {
                file: &file,
                source: EDITED,
            })
            .expect("next edit succeeds");
        for program in &service.programs[..2] {
            assert_eq!(program.session.source(&file).unwrap(), Some(EDITED));
            assert_eq!(program.session.revision(&file).unwrap(), Some(1));
        }
        assert_fresh(service);
    }
}

#[test]
fn an_unpublished_open_does_not_add_its_anchor_or_change_selection() {
    let mut workspace = Workspace::new();
    let file = workspace.shared.clone();
    let service = &mut workspace.service;
    let before = Published::capture(service);
    assert_eq!(
        service.change_buffer_with(
            BufferChange::Open {
                file: &file,
                source: EDITED
            },
            |index| {
                if index == 1 {
                    Err("later preparation declined".to_string())
                } else {
                    Ok(())
                }
            }
        ),
        Err(QueryError::Request(
            "later preparation declined".to_string()
        ))
    );
    before.assert_unchanged(service);
    service
        .open_buffer(&file, EDITED)
        .expect("next open succeeds");
    assert_eq!(service.programs.len(), 3);
    assert!(service.programs[2].target.is_document(&file));
    assert_eq!(service.current, Some(1));
    assert_fresh(service);
}

#[test]
fn an_unpublished_close_preserves_buffer_position_anchor_and_revisions() {
    let mut workspace = Workspace::new();
    let file = workspace.shared.clone();
    let service = &mut workspace.service;
    service
        .open_buffer("untitled:before", "fn before() {}\n")
        .expect("first buffer");
    service.open_buffer(&file, EDITED).expect("shared buffer");
    service
        .open_buffer("untitled:after", "fn after() {}\n")
        .expect("last buffer");
    let before = Published::capture(service);
    let counts = service
        .sessions()
        .map(Session::query_counts)
        .collect::<Vec<_>>();
    assert_eq!(
        service.change_buffer_with(BufferChange::Close { file: &file }, |index| {
            if index == 1 {
                Err("later preparation declined".to_string())
            } else {
                Ok(())
            }
        }),
        Err(QueryError::Request(
            "later preparation declined".to_string()
        ))
    );
    before.assert_unchanged(service);
    assert_eq!(
        service
            .sessions()
            .map(Session::query_counts)
            .collect::<Vec<_>>(),
        counts,
        "discarded rebuilt sessions own separate databases"
    );
    service.close(&file).expect("next close succeeds");
    assert_eq!(service.programs.len(), before.targets.len() - 1);
    assert_eq!(service.current, Some(service.programs.len() - 1));
    assert!(
        !service
            .buffers
            .iter()
            .any(|(open, _)| wizc::project::same_file(open, &file))
    );
    for program in &service.programs[..2] {
        assert_eq!(program.session.source(&file).unwrap(), Some(SAVED));
        assert_eq!(program.session.revision(&file).unwrap(), Some(2));
    }
    assert_fresh(service);
}

#[test]
fn graph_reload_and_incremental_preparations_share_one_publication_boundary() {
    for reload_first in [false, true] {
        let workspace = Workspace::new();
        let src = workspace.root.join("src");
        std::fs::create_dir_all(&src).expect("project source directory");
        let main = src.join("main.wzi");
        let shared = src.join("shared.wzi");
        std::fs::write(
            &main,
            "import shared\nfn main() { let _: Int = shared.value() }\n",
        )
        .expect("project entry");
        std::fs::write(&shared, SAVED).expect("project shared module");
        std::fs::write(src.join("extra.wzi"), "pub fn answer() -> Int { 9 }\n")
            .expect("new dependency");
        let file = shared.to_string_lossy().into_owned();
        let mut service = Service::new();
        let solo = workspace.root.join("solo.wzi");
        std::fs::write(
            &solo,
            "fn main() {}
",
        )
        .expect("unrelated program");
        let mut targets = vec![
            ProgramTarget::File(main),
            ProgramTarget::Project(workspace.root.clone()),
        ];
        if !reload_first {
            targets.reverse();
        }
        targets.push(ProgramTarget::File(solo));
        for target in targets {
            let request = CompilerRequest::new(CompilerProfile::default());
            let session = target
                .load_confined(&request, &[], None)
                .expect("target opens");
            request.try_publish().unwrap();
            service.programs.push(OpenProgram { target, session });
        }
        service.current = Some(1);
        let before = Published::capture(&service);
        let counts = service
            .sessions()
            .map(Session::query_counts)
            .collect::<Vec<_>>();
        let changed = "import extra\npub fn value() -> Int { extra.answer() }\n";
        let result = service.change_buffer_with(
            BufferChange::Edit {
                file: &file,
                source: changed,
            },
            |index| {
                if index == 1 {
                    Err("later preparation declined".to_string())
                } else {
                    Ok(())
                }
            },
        );
        assert_eq!(
            result,
            Err(QueryError::Request(
                "later preparation declined".to_string()
            ))
        );
        before.assert_unchanged(&service);
        assert_eq!(
            service.programs[0].session.query_counts() == counts[0],
            reload_first
        );
        assert_eq!(service.programs[1].session.query_counts(), counts[1]);
        assert_eq!(service.programs[2].session.query_counts(), counts[2]);
        service
            .change_buffer(BufferChange::Edit {
                file: &file,
                source: changed,
            })
            .expect("mixed update succeeds");
        for (index, program) in service.programs.iter().enumerate() {
            assert_eq!(
                Arc::ptr_eq(&program.session.checked, &before.checked[index]),
                index == 2,
                "only the program outside the import graph keeps its checked result"
            );
        }
        assert_eq!(service.programs[2].session.query_counts(), counts[2]);
        for session in service.sessions().take(2) {
            assert_eq!(session.source(&file).unwrap(), Some(changed));
            assert_eq!(session.revision(&file).unwrap(), Some(1));
            assert!(
                session
                    .index_of(&src.join("extra.wzi").to_string_lossy())
                    .unwrap()
                    .is_some()
            );
        }
        assert_fresh(&service);
    }
}

#[test]
fn repeated_shared_module_edits_reuse_unrelated_bodies_in_every_client() {
    let mut workspace = Workspace::new();
    let file = workspace.shared.clone();
    let source = |value: u32| {
        format!(
            "pub fn value() -> Int {{ {value} }}
pub fn other() -> Int {{ 7 }}
"
        )
    };
    let results = |session: &Session| {
        let request = CompilerRequest::new(CompilerProfile::default());
        let mut results = session.inference_results_with_request(&request).unwrap();
        request.try_publish().unwrap();
        results.retain(|result| result.module == "shared" && result.name == "other");
        results.pop().expect("other is published")
    };
    workspace
        .service
        .change_buffer(BufferChange::Edit {
            file: &file,
            source: &source(0),
        })
        .expect("shared module gains an unrelated function");
    let first: Vec<_> = workspace.service.sessions().map(results).collect();
    assert_eq!(first.len(), 2);
    for edit in 1..=8 {
        let before: Vec<_> = workspace
            .service
            .sessions()
            .map(Session::semantic_query_counts)
            .collect();
        workspace
            .service
            .change_buffer(BufferChange::Edit {
                file: &file,
                source: &source(edit),
            })
            .expect("shared module edit");
        for ((session, before), first) in workspace.service.sessions().zip(before).zip(&first) {
            let after = session.semantic_query_counts();
            assert_eq!(after.inference_executions - before.inference_executions, 1);
            assert_eq!(after.linearity_executions - before.linearity_executions, 1);
            let other = results(session);
            assert_eq!(other.identity, first.identity);
            assert_eq!(other.linearity_identity, first.linearity_identity);
            assert_eq!(other.effect_identity, first.effect_identity);
        }
        assert_fresh(&workspace.service);
    }
}

#[test]
fn saving_the_package_file_reloads_the_packages_a_session_holds() {
    let workspace = Workspace::new();
    let local = workspace.root.join("local");
    std::fs::create_dir_all(local.join("src")).expect("dependency");
    std::fs::write(
        local.join("wzi.toml"),
        "[package]\nname = \"local\"\nversion = \"0.1.0\"\n",
    )
    .expect("dependency file");
    std::fs::write(local.join("src/util.wzi"), "pub fn one() -> Int { 1 }\n").expect("module");
    let app = workspace.root.join("app");
    std::fs::create_dir_all(app.join("src")).expect("app");
    let with = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n\n[dependencies]\nlocal = { path = \"../local\" }\n";
    let without = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";
    std::fs::write(app.join("wzi.toml"), with).expect("package file");
    std::fs::write(
        app.join("src/main.wzi"),
        "import local.util\nfn main() { let _: Int = util.one() }\n",
    )
    .expect("main");
    let request = CompilerRequest::new(CompilerProfile::default());
    wizc::package::update(&request, &app, false, &[]).expect("lock");
    let target = ProgramTarget::Project(app.clone());
    let session = target
        .load_confined(&request, &[], None)
        .expect("target opens");
    let mut service = Service::new();
    service.programs.push(OpenProgram { target, session });
    service.current = Some(0);
    let diagnostics = |service: &Service| -> Vec<&'static str> {
        service.programs[0]
            .session
            .checked
            .module_tables()
            .iter()
            .flat_map(|table| table.diagnostics.iter().map(|d| d.code))
            .collect()
    };
    assert!(diagnostics(&service).is_empty());
    std::fs::write(app.join("wzi.toml"), without).expect("dependency dropped");
    wizc::package::update(&request, &app, false, &[]).expect("lock");
    let file = app.join("wzi.toml").to_string_lossy().into_owned();
    service
        .change_buffer(BufferChange::Edit {
            file: &file,
            source: without,
        })
        .expect("package file edit");
    assert_eq!(diagnostics(&service), ["unknown-module"]);
}
