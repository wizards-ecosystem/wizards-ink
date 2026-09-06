use super::*;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use wizc::api::Session;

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
                "import shared as shared\nfn main() { let _: Int = shared.value() }\n",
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
    current: Option<usize>,
    targets: Vec<ProgramTarget>,
    checked: Vec<Arc<wizc::check::Checked>>,
    sources: Vec<Vec<(String, String, Option<u64>)>>,
}

impl Published {
    fn capture(service: &Service) -> Self {
        Self {
            buffers: service.buffers.clone(),
            current: service.current,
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
                        .into_iter()
                        .map(|file| {
                            let source =
                                session.source(&file).expect("published source").to_string();
                            let revision = session.revision(&file);
                            (file, source, revision)
                        })
                        .collect()
                })
                .collect(),
        }
    }

    fn assert_unchanged(&self, service: &Service) {
        assert_eq!(service.buffers, self.buffers);
        assert_eq!(service.current, self.current);
        assert_eq!(service.programs.len(), self.targets.len());
        for (index, program) in service.programs.iter().enumerate() {
            assert!(program.target.same_as(&self.targets[index]));
            assert!(Arc::ptr_eq(&program.session.checked, &self.checked[index]));
            for (file, source, revision) in &self.sources[index] {
                assert_eq!(program.session.source(file), Some(source.as_str()));
                assert_eq!(program.session.revision(file), *revision);
            }
            assert_eq!(program.session.files().len(), self.sources[index].len());
        }
    }
}

fn assert_fresh(service: &Service) {
    for program in &service.programs {
        let fresh = program
            .target
            .load_confined(
                &CompilerRequest::new(CompilerProfile::default()),
                &service.buffers,
                service.root.as_ref(),
            )
            .expect("fresh target");
        assert_eq!(program.session.files(), fresh.files());
        assert_eq!(
            program.session.checked.module_tables(),
            fresh.checked.module_tables()
        );
        for file in fresh.files() {
            assert_eq!(program.session.source(&file), fresh.source(&file));
        }
    }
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
    let response =
        service.open_buffer_prepared_with_request(&request, &file, EDITED.to_string(), || {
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
    service
        .open_buffer(&file, EDITED.to_string())
        .expect("fresh request succeeds");
    assert_eq!(service.programs.len(), before.targets.len() + 1);
    assert_fresh(service);
}

#[test]
fn a_later_declined_preparation_restores_the_buffer_and_every_program() {
    for already_buffered in [false, true] {
        let mut workspace = Workspace::new();
        let file = workspace.shared.clone();
        let service = &mut workspace.service;
        service
            .open_buffer("untitled:before", "fn before() {}\n".to_string())
            .expect("unrelated buffer");
        if already_buffered {
            service
                .change_buffer(BufferChange::Edit {
                    file: file.clone(),
                    source: SAVED.to_string(),
                })
                .expect("unchanged buffer");
        }
        service
            .open_buffer("untitled:after", "fn after() {}\n".to_string())
            .expect("unrelated buffer");
        let before = Published::capture(service);
        let counts = service
            .sessions()
            .map(Session::query_counts)
            .collect::<Vec<_>>();
        let mut admitted = Vec::new();
        let result = service.change_buffer_with(
            BufferChange::Edit {
                file: file.clone(),
                source: EDITED.to_string(),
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
                file: file.clone(),
                source: EDITED.to_string(),
            })
            .expect("next edit succeeds");
        for program in &service.programs[..2] {
            assert_eq!(program.session.source(&file), Some(EDITED));
            assert_eq!(program.session.revision(&file), Some(1));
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
                file: file.clone(),
                source: EDITED.to_string()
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
        .open_buffer(&file, EDITED.to_string())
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
        .open_buffer("untitled:before", "fn before() {}\n".to_string())
        .expect("first buffer");
    service
        .open_buffer(&file, EDITED.to_string())
        .expect("shared buffer");
    service
        .open_buffer("untitled:after", "fn after() {}\n".to_string())
        .expect("last buffer");
    let before = Published::capture(service);
    let counts = service
        .sessions()
        .map(Session::query_counts)
        .collect::<Vec<_>>();
    assert_eq!(
        service.change_buffer_with(BufferChange::Close { file: file.clone() }, |index| {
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
        assert_eq!(program.session.source(&file), Some(SAVED));
        assert_eq!(program.session.revision(&file), Some(2));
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
            "import shared as shared\nfn main() { let _: Int = shared.value() }\n",
        )
        .expect("project entry");
        std::fs::write(&shared, SAVED).expect("project shared module");
        std::fs::write(src.join("extra.wzi"), "pub fn answer() -> Int { 9 }\n")
            .expect("new dependency");
        let file = shared.to_string_lossy().into_owned();
        let mut service = Service::new();
        let mut targets = [
            ProgramTarget::File(main),
            ProgramTarget::Project(workspace.root.clone()),
        ];
        if !reload_first {
            targets.reverse();
        }
        for target in targets {
            let session = target
                .load_confined(&CompilerRequest::new(CompilerProfile::default()), &[], None)
                .expect("target opens");
            service.programs.push(OpenProgram { target, session });
        }
        service.current = Some(1);
        let before = Published::capture(&service);
        let counts = service
            .sessions()
            .map(Session::query_counts)
            .collect::<Vec<_>>();
        let changed = "import extra as extra\npub fn value() -> Int { extra.answer() }\n";
        let result = service.change_buffer_with(
            BufferChange::Edit {
                file: file.clone(),
                source: changed.to_string(),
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
        service
            .change_buffer(BufferChange::Edit {
                file: file.clone(),
                source: changed.to_string(),
            })
            .expect("mixed update succeeds");
        for session in service.sessions() {
            assert_eq!(session.source(&file), Some(changed));
            assert_eq!(session.revision(&file), Some(1));
            assert!(
                session
                    .index_of(&src.join("extra.wzi").to_string_lossy())
                    .is_some()
            );
        }
        assert_fresh(&service);
    }
}
