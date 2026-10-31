use std::cell::Cell;
use std::collections::HashMap;

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

use crate::lsp::documents::diagnostic_publications;
use crate::lsp::identity::to_uri;
use crate::queries::QueryError;
use crate::serve::tests::{PROGRAM, scratch};

use super::*;

fn stage_changed_document(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    file: &str,
    version: i64,
) -> Result<crate::lsp::documents::StagedDocumentMaps, QueryError> {
    let mut staged = crate::lsp::documents::copy_document_maps(request, document_uris, versions)?;
    let key = crate::lsp::identity::version_key_with_request(request, file)?;
    crate::lsp::documents::insert_version_entry(request, &mut staged, key, version)?;
    Ok(staged)
}

fn stage_closed_document(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    file: &str,
) -> Result<crate::lsp::documents::StagedDocumentMaps, QueryError> {
    let mut staged = crate::lsp::documents::copy_document_maps(request, document_uris, versions)?;
    let key = crate::lsp::identity::version_key_with_request(request, file)?;
    crate::lsp::documents::remove_entry(
        request,
        &mut staged.document_uris,
        &mut staged.precharged_entries,
        &key,
    )?;
    crate::lsp::documents::remove_entry(
        request,
        &mut staged.versions,
        &mut staged.precharged_entries,
        &key,
    )?;
    Ok(staged)
}

#[test]
fn typed_diagnostic_batch_reaches_answer_admission_and_zero_bytes_stays_sticky() {
    use crate::queries::Service;
    use wizc::api::{At, FileDiagnostic};
    use wizc::compiler_control::{CompilerLimits, CompilerRequest};
    use wizc::diagnostics::Diagnostic;
    use wizc::span::Span;

    let file = "untitled:large-publication";
    let mut service = Service::new();
    service
        .open_buffer(file, "fn main() {}\n".to_string())
        .unwrap();
    let diagnostics: Vec<_> = (0..128)
        .map(|_| FileDiagnostic {
            file: file.to_string(),
            start: At { line: 0, column: 0 },
            end: At { line: 0, column: 2 },
            diagnostic: Diagnostic::error("typed", Span::new(0, 2), "typed diagnostic"),
        })
        .collect();
    let request = CompilerRequest::new(
        CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    let publications = diagnostic_publications(
        &request,
        service.view(),
        &HashMap::new(),
        &HashMap::new(),
        &diagnostics,
    )
    .unwrap();
    assert_eq!(publications[0].1.diagnostics.len(), diagnostics.len());
    let error = crate::lsp::transport::prepare_json(
        &request,
        &crate::lsp::transport::Notification {
            jsonrpc: "2.0",
            method: "textDocument/publishDiagnostics",
            params: &publications[0].1,
        },
    )
    .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert!(matches!(
        request.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn a_diagnostic_batch_shares_one_answer_limit_and_rolls_back_as_a_whole() {
    use crate::lsp::{
        documents::DocumentChange, documents::DocumentState, documents::document_entry_count,
        documents::precharge_document_entry_retirement, documents::prepare_documents,
        documents::prepare_publications, identity::version_key,
    };
    use crate::queries::{QueryError, Service};
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

    let file = "untitled:publication-a";
    let other = "untitled:publication-b";
    let original = "fn value() -> Int { 1 }\n";
    let changed = "fn value() -> Int { missing }\n";
    let mut service = Service::new();
    service.open_buffer(file, original.to_string()).unwrap();
    service
        .open_buffer(other, "fn other() {}\n".to_string())
        .unwrap();
    let mut uris: std::collections::HashMap<String, String> = [
        (version_key(file), file.to_string()),
        (version_key(other), other.to_string()),
    ]
    .into();
    let mut versions: std::collections::HashMap<String, i64> =
        [(version_key(file), 1), (version_key(other), 1)].into();
    let mut published = uris.clone();
    let mut next_versions = versions.clone();
    next_versions.insert(version_key(file), 2);
    let revision = service.session_of(file).unwrap().revision(file);

    let mut expected = Service::new();
    expected.open_buffer(file, changed.to_string()).unwrap();
    expected
        .open_buffer(other, "fn other() {}\n".to_string())
        .unwrap();
    let expected_request = CompilerRequest::new(CompilerProfile::default());
    let precharged_entries =
        document_entry_count(&expected_request, uris.len(), next_versions.len(), 0).unwrap();
    precharge_document_entry_retirement(&expected_request, precharged_entries).unwrap();
    let prepared = prepare_publications(
        &expected_request,
        expected.view(),
        uris.clone(),
        next_versions.clone(),
        DocumentState::new(&uris, &versions, &published),
        precharged_entries,
    )
    .unwrap();
    assert_eq!(prepared.bodies.len(), 2);
    let exact = prepared
        .bodies
        .iter()
        .map(|body| body.len() as u64)
        .sum::<u64>();
    assert!(exact > prepared.bodies[0].len() as u64);
    expected_request.try_publish().unwrap();
    let request = CompilerRequest::new(
        CompilerLimits {
            answer_bytes: exact - 1,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let rejected = stage_changed_document(&request, &uris, &versions, file, 2).and_then(|staged| {
        prepare_documents(
            &request,
            &mut service,
            DocumentChange::Open {
                file,
                source: changed,
            },
            staged,
            DocumentState::new(&uris, &versions, &published),
        )
    });
    assert!(matches!(
        rejected,
        Err(QueryError::Compiler(CompilerError::BudgetExceeded { .. }))
    ));
    assert_eq!(
        service.session_of(file).unwrap().source(file).unwrap(),
        Some(original)
    );
    assert_eq!(service.session_of(file).unwrap().revision(file), revision);
    assert_eq!(versions[&version_key(file)], 1);
    assert_eq!(published, uris);
    assert!(matches!(
        request.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));

    let request = CompilerRequest::new(
        CompilerLimits {
            answer_bytes: exact,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap(),
    );
    let prepared = stage_changed_document(&request, &uris, &versions, file, 2)
        .and_then(|staged| {
            prepare_documents(
                &request,
                &mut service,
                DocumentChange::Open {
                    file,
                    source: changed,
                },
                staged,
                DocumentState::new(&uris, &versions, &published),
            )
        })
        .unwrap();
    assert_eq!(
        prepared
            .bodies
            .iter()
            .map(|body| body.len() as u64)
            .sum::<u64>(),
        exact
    );
    let mut output = Vec::new();
    prepared
        .commit(&mut output, &mut uris, &mut versions, &mut published)
        .unwrap();
    assert_eq!(
        service.session_of(file).unwrap().source(file).unwrap(),
        Some(changed)
    );
    assert_eq!(versions[&version_key(file)], 2);
    let messages = unframe(&output);
    assert_eq!(messages.len(), 2);
    assert_eq!(messages[0]["method"], "textDocument/publishDiagnostics");
    assert_eq!(messages[0]["params"]["uri"], file);
    assert_eq!(messages[0]["params"]["version"], 2);
    assert_eq!(messages[1]["method"], "textDocument/publishDiagnostics");
    assert_eq!(messages[1]["params"]["uri"], other);
    assert_eq!(messages[1]["params"]["version"], 1);
    assert!(
        !messages[0]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(
        messages[1]["params"]["diagnostics"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn changed_and_closed_document_staging_has_exact_work_and_storage_boundaries() {
    use crate::lsp::{
        documents::DocumentChange, documents::DocumentState, documents::prepare_documents,
        identity::version_key,
    };
    use crate::queries::{QueryError, Service};
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };

    for close in [false, true] {
        let file = "untitled:publication-current";
        let original = "fn current() -> Int { 1 }\n";
        let changed = "fn current() -> Int { missing }\n";
        let opened = || {
            let mut service = Service::new();
            service.open_buffer(file, original.to_string()).unwrap();
            let uris: HashMap<String, String> = [(version_key(file), file.to_string())].into();
            let versions: HashMap<String, i64> = [(version_key(file), 1)].into();
            let published = uris.clone();
            (service, uris, versions, published)
        };
        let run = |request: &CompilerRequest,
                   service: &mut Service,
                   uris: &HashMap<String, String>,
                   versions: &HashMap<String, i64>,
                   published: &HashMap<String, String>| {
            let staged = if close {
                stage_closed_document(request, uris, versions, file)?
            } else {
                stage_changed_document(request, uris, versions, file, 2)?
            };
            let change = if close {
                DocumentChange::Close { file }
            } else {
                DocumentChange::Open {
                    file,
                    source: changed,
                }
            };
            prepare_documents(
                request,
                service,
                change,
                staged,
                DocumentState::new(uris, versions, published),
            )
        };

        let (mut service, mut uris, mut versions, mut published) = opened();
        let request = CompilerRequest::new(CompilerProfile::default());
        let prepared = run(&request, &mut service, &uris, &versions, &published).unwrap();
        let usage = request.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        let mut output = Vec::new();
        prepared
            .commit(&mut output, &mut uris, &mut versions, &mut published)
            .unwrap();
        if close {
            assert!(service.session_of(file).is_none());
            assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
        } else {
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(changed)
            );
            assert_eq!(versions[&version_key(file)], 2);
        }

        let (mut service, mut uris, mut versions, mut published) = opened();
        let request = CompilerRequest::new(profile(usage.work, usage.storage));
        let prepared = run(&request, &mut service, &uris, &versions, &published).unwrap();
        assert_eq!(request.usage(), usage);
        let mut output = Vec::new();
        prepared
            .commit(&mut output, &mut uris, &mut versions, &mut published)
            .unwrap();
        if close {
            assert!(service.session_of(file).is_none());
            assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
        } else {
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(changed)
            );
            assert_eq!(versions[&version_key(file)], 2);
        }

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let (mut service, uris, versions, published) = opened();
            let original_uris = uris.clone();
            let original_versions = versions.clone();
            let original_published = published.clone();
            let uri_capacity = uris.capacity();
            let version_capacity = versions.capacity();
            let published_capacity = published.capacity();
            let revision = service.session_of(file).unwrap().revision(file);
            let request = CompilerRequest::new(profile(work, storage));
            let failure = run(&request, &mut service, &uris, &versions, &published)
                .err()
                .expect("a one-under limit must refuse publication");
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(service.sessions().count(), 1);
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(original)
            );
            assert_eq!(service.session_of(file).unwrap().revision(file), revision);
            assert_eq!(uris, original_uris);
            assert_eq!(versions, original_versions);
            assert_eq!(published, original_published);
            assert_eq!(uris.capacity(), uri_capacity);
            assert_eq!(versions.capacity(), version_capacity);
            assert_eq!(published.capacity(), published_capacity);
            assert_eq!(
                run(&request, &mut service, &uris, &versions, &published)
                    .err()
                    .expect("the refusal must be sticky"),
                failure
            );
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }
    }
}

#[test]
fn cancelling_a_ready_change_or_close_keeps_documents_and_publications() {
    use crate::lsp::{
        documents::DocumentChange, documents::DocumentState, documents::StagedDocumentMaps,
        documents::prepare_documents, documents::prepare_publications, identity::version_key,
    };
    use crate::queries::{QueryError, Service};
    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest, CompilerUsage};

    for close in [false, true] {
        let file = "untitled:late-publication";
        let original = "fn value() -> Int { 1 }\n";
        let changed = "fn value() -> Int { missing }\n";
        let mut service = Service::new();
        service.open_buffer(file, original.to_string()).unwrap();
        let mut uris: std::collections::HashMap<String, String> =
            [(version_key(file), file.to_string())].into();
        let mut versions: std::collections::HashMap<String, i64> = [(version_key(file), 1)].into();
        let mut published = uris.clone();
        let original_uris = uris.clone();
        let original_versions = versions.clone();
        let original_published = published.clone();
        let uri_capacity = uris.capacity();
        let version_capacity = versions.capacity();
        let published_capacity = published.capacity();
        let revision = service.session_of(file).unwrap().revision(file);
        let request = CompilerRequest::new(CompilerProfile::default());
        let staged = if close {
            stage_closed_document(&request, &uris, &versions, file).unwrap()
        } else {
            stage_changed_document(&request, &uris, &versions, file, 2).unwrap()
        };
        let StagedDocumentMaps {
            document_uris: next_uris,
            versions: next_versions,
            precharged_entries,
            ..
        } = staged;
        let cancel = request.cancel_handle();
        let ready_usage = Cell::new(None::<CompilerUsage>);
        let prepare = |view: crate::queries::WorkspaceView<'_>| {
            let prepared = prepare_publications(
                &request,
                view,
                next_uris,
                next_versions,
                DocumentState::new(&uris, &versions, &published),
                precharged_entries,
            )?;
            assert_eq!(prepared.bodies.len(), 1);
            let notification: Value = serde_json::from_str(&prepared.bodies[0]).unwrap();
            if close {
                assert_eq!(
                    notification,
                    json!({
                        "jsonrpc": "2.0",
                        "method": "textDocument/publishDiagnostics",
                        "params": { "uri": file, "diagnostics": [] },
                    })
                );
            } else {
                assert_eq!(notification["method"], "textDocument/publishDiagnostics");
                assert_eq!(notification["params"]["uri"], file);
                assert_eq!(notification["params"]["version"], 2);
                assert!(
                    !notification["params"]["diagnostics"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                );
            }
            ready_usage.set(Some(request.usage()));
            assert!(cancel.cancel());
            Ok(prepared)
        };
        let rejected = if close {
            service.close_view_prepared_with_request(&request, file, prepare)
        } else {
            let source = request.copy_text(changed).unwrap();
            service.open_buffer_view_prepared_with_request(&request, file, source, prepare)
        };
        assert!(matches!(
            rejected,
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(ready_usage.get(), Some(request.usage()));
        assert_eq!(
            service.session_of(file).unwrap().source(file).unwrap(),
            Some(original)
        );
        assert_eq!(service.session_of(file).unwrap().revision(file), revision);
        assert_eq!(uris, original_uris);
        assert_eq!(versions, original_versions);
        assert_eq!(published, original_published);
        assert_eq!(uris.capacity(), uri_capacity);
        assert_eq!(versions.capacity(), version_capacity);
        assert_eq!(published.capacity(), published_capacity);
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

        let request = CompilerRequest::new(CompilerProfile::default());
        let staged = if close {
            stage_closed_document(&request, &uris, &versions, file).unwrap()
        } else {
            stage_changed_document(&request, &uris, &versions, file, 2).unwrap()
        };
        let change = if close {
            DocumentChange::Close { file }
        } else {
            DocumentChange::Open {
                file,
                source: changed,
            }
        };
        let prepared = prepare_documents(
            &request,
            &mut service,
            change,
            staged,
            DocumentState::new(&uris, &versions, &published),
        )
        .unwrap();
        let mut output = Vec::new();
        prepared
            .commit(&mut output, &mut uris, &mut versions, &mut published)
            .unwrap();
        if close {
            assert!(service.session_of(file).is_none());
            assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
            assert!(
                unframe(&output)[0]["params"]["diagnostics"]
                    .as_array()
                    .unwrap()
                    .is_empty()
            );
        } else {
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(changed)
            );
            assert_eq!(versions[&version_key(file)], 2);
        }
    }
}

#[test]
fn did_change_and_save_retire_staged_maps_when_reload_fails() {
    const MAIN: &str = "import shared\nfn main() -> Int { shared.value() }\n";
    const ORIGINAL: &str = "pub fn value() -> Int { 1 }\n";
    const MISSING: &str = "import absent\npub fn value() -> Int { absent.value() }\n";

    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-reload-load-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let main = root.join("main.wzi");
    let shared = root.join("shared.wzi");
    let file = shared.display().to_string();
    let key = crate::lsp::identity::version_key(&file);

    let opened = || {
        std::fs::write(&main, MAIN).unwrap();
        std::fs::write(&shared, ORIGINAL).unwrap();
        let mut service = crate::queries::Service::new();
        service
            .call("open", &json!({ "file": main.display().to_string() }))
            .unwrap();
        service.open_buffer(&file, ORIGINAL.to_string()).unwrap();
        std::fs::remove_file(&main).unwrap();
        let uris = HashMap::from([(key.clone(), to_uri(&file))]);
        let versions = HashMap::from([(key.clone(), 1)]);
        let published = uris.clone();
        (service, uris, versions, published)
    };
    let run = |request: &CompilerRequest,
               service: &mut crate::queries::Service,
               uris: &HashMap<String, String>,
               versions: &HashMap<String, i64>,
               published: &HashMap<String, String>,
               save: bool| {
        let next = (|| {
            let mut staged = crate::lsp::documents::copy_document_maps(request, uris, versions)?;
            if !save {
                let key = crate::lsp::identity::version_key_with_request(request, &file)?;
                crate::lsp::documents::insert_version_entry(request, &mut staged, key, 2)?;
            }
            Ok::<_, QueryError>(staged)
        })();
        let prepared = next.and_then(|staged| {
            crate::lsp::documents::prepare_documents(
                request,
                service,
                crate::lsp::documents::DocumentChange::Open {
                    file: &file,
                    source: MISSING,
                },
                staged,
                crate::lsp::documents::DocumentState::new(uris, versions, published),
            )
        });
        let failure = match prepared {
            Ok(_) => panic!("a reload with a missing import must fail"),
            Err(failure) => failure,
        };
        let load = matches!(&failure, QueryError::Compiler(CompilerError::Load(_)));
        let mut out = Vec::new();
        crate::lsp::transport::publish_notification_failure(
            &mut out,
            request,
            if save {
                "document save reload failed"
            } else {
                "document reload failed"
            },
            failure,
        )
        .unwrap();
        (out, load)
    };

    for save in [false, true] {
        let (mut service, uris, versions, published) = opened();
        let measured = CompilerRequest::new(CompilerProfile::default());
        let (expected, load) = run(&measured, &mut service, &uris, &versions, &published, save);
        assert!(load, "the real reload must produce a Load error");
        assert!(
            unframe(&expected)[0]["params"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("reload failed"))
        );
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert!(matches!(
            measured.try_publish(),
            Err(CompilerError::Load(_))
        ));
        assert_eq!(
            service.session_of(&file).unwrap().source(&file).unwrap(),
            Some(ORIGINAL)
        );

        let (mut service, uris, versions, published) = opened();
        let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
        assert_eq!(
            run(&exact, &mut service, &uris, &versions, &published, save,),
            (expected, true)
        );
        assert_eq!(exact.usage(), usage);
        assert!(matches!(exact.try_publish(), Err(CompilerError::Load(_))));
        assert_eq!(
            service.session_of(&file).unwrap().source(&file).unwrap(),
            Some(ORIGINAL)
        );

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let (mut service, uris, versions, published) = opened();
            let request = CompilerRequest::new(request_profile(work, storage));
            let (out, _) = run(&request, &mut service, &uris, &versions, &published, save);
            assert_eq!(unframe(&out)[0]["method"], "window/showMessage");
            assert!(matches!(
                request.try_publish(),
                Err(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(
                service.session_of(&file).unwrap().source(&file).unwrap(),
                Some(ORIGINAL)
            );
        }
    }
    std::fs::remove_dir_all(root).unwrap();
}

#[test]
fn opening_a_document_publishes_its_diagnostics() {
    let path = scratch("lsp_open.wzi", PROGRAM);
    let out = talk(&script(&[&opened(&path, BROKEN), &bye()]));
    let found = publishes(&out, "lsp_open.wzi").expect("a publish")["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .clone();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["code"], json!("missing-effect"));
    assert_eq!(found[0]["severity"], json!(1));
}

#[test]
fn a_clean_file_publishes_an_empty_list_so_squiggles_clear() {
    let path = scratch("lsp_clean.wzi", PROGRAM);
    let out = talk(&script(&[&opened(&path, PROGRAM), &bye()]));
    assert_eq!(
        publishes(&out, "lsp_clean.wzi").expect("a publish")["params"]["diagnostics"],
        json!([])
    );
}

#[test]
fn a_save_snapshot_replaces_the_open_buffer_before_publication() {
    let path = scratch("lsp_save_snapshot.wzi", PROGRAM);
    let out = talk(&script(&[
        &opened(&path, PROGRAM),
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didSave",
            "params": {
                "textDocument": { "uri": to_uri(&path) },
                "text": BROKEN,
            },
        })],
        &bye(),
    ]));
    let diagnostics = publishes(&out, "lsp_save_snapshot.wzi").expect("save publication")["params"]
        ["diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "missing-effect");
}

#[test]
fn a_second_document_does_not_evict_the_first() {
    let first = scratch("lsp_first.wzi", BROKEN);
    let second = scratch("lsp_second.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&first) });
    let out = talk(&script(&[
        &opened(&first, BROKEN),
        &opened(&second, PROGRAM),
        &[
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didSave",
                "params": { "textDocument": document },
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                "params": { "textDocument": document, "options": {} },
            }),
        ],
        &bye(),
    ]));
    // The first file's diagnostics are still refreshed...
    let found = publishes(&out, "lsp_first.wzi").expect("a publish")["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .clone();
    assert_eq!(found.len(), 1, "{found:?}");
    // ...and formatting it still works.
    assert!(reply(&out, 2)["result"].is_array(), "{:?}", reply(&out, 2));
}

#[test]
fn a_shared_module_diagnostic_is_published_once() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-shared-diagnostic-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch directory");
    let numbers = root.join("numbers.wzi");
    let first = root.join("first.wzi");
    let second = root.join("second.wzi");
    let entry = "import numbers\n\nfn main() {\n    let _ = numbers.value()\n}\n";
    std::fs::write(&numbers, "pub fn value() -> Int { \"wrong\" }\n")
        .expect("broken shared module");
    std::fs::write(&first, entry).expect("first entry");
    std::fs::write(&second, entry).expect("second entry");
    let numbers_uri = to_uri(&numbers.to_string_lossy());
    let out = talk(&script(&[
        &opened(&first.to_string_lossy(), entry),
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": to_uri(&second.to_string_lossy()),
                    "languageId": "wizzy",
                    "version": 1,
                    "text": entry,
                },
            },
        })],
        &bye(),
    ]));
    let diagnostics = out
        .iter()
        .rfind(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == numbers_uri
        })
        .expect("shared diagnostics")["params"]["diagnostics"]
        .as_array()
        .expect("diagnostic list");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn a_buffer_with_no_file_on_disk_is_still_a_program() {
    let out = talk(&script(&[&opened("untitled1.wzi", BROKEN), &bye()]));
    let found = publishes(&out, "untitled1.wzi").expect("a publish")["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics")
        .clone();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["code"], json!("missing-effect"));
}

#[test]
fn a_change_with_nothing_in_it_changes_nothing() {
    let path = scratch("lsp_nochange.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&path), "version": 2 });
    let out = talk(&script(&[
        &opened(&path, PROGRAM),
        &[
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": { "textDocument": document, "contentChanges": [] },
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                "params": { "textDocument": document, "options": {} },
            }),
        ],
        &bye(),
    ]));
    let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
    assert_eq!(edits[0]["newText"], json!(PROGRAM), "the document survived");
}

#[test]
fn a_range_change_is_ignored_rather_than_obeyed() {
    // The server advertises whole-document sync; a client sending ranges
    // must not have its buffer replaced by the fragment.
    let path = scratch("lsp_range.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&path), "version": 2 });
    let out = talk(&script(&[
        &opened(&path, PROGRAM),
        &[
            json!({
                "jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": {
                    "textDocument": document,
                    "contentChanges": [{
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 1 },
                        },
                        "text": "x",
                    }],
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                "params": { "textDocument": document, "options": {} },
            }),
        ],
        &bye(),
    ]));
    let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
    assert_eq!(edits[0]["newText"], json!(PROGRAM));
}

#[test]
fn typed_diagnostic_publications_preserve_utf16_payloads_and_clean_files() {
    use crate::queries::{QueryError, Service};
    use wizc::api::{At, FileDiagnostic};
    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
    use wizc::diagnostics::{Diagnostic, Severity};
    use wizc::span::Span;

    let file = "untitled:typed-diagnostics";
    let clean = "untitled:typed-clean";
    let mut service = Service::new();
    service
        .open_buffer(file, "// \u{e9}\u{1f600}\nfn main() {}\n".to_string())
        .unwrap();
    service
        .open_buffer(clean, "fn main() {}\n".to_string())
        .unwrap();
    let uris = std::collections::HashMap::from([(
        crate::lsp::identity::version_key(file),
        file.to_string(),
    )]);
    let versions = std::collections::HashMap::from([(crate::lsp::identity::version_key(file), 7)]);
    let diagnostics: Vec<_> = [("first", Severity::Error), ("second", Severity::Warning)]
        .into_iter()
        .map(|(code, severity)| FileDiagnostic {
            file: file.to_string(),
            start: At { line: 0, column: 3 },
            end: At { line: 0, column: 5 },
            diagnostic: Diagnostic {
                severity,
                ..Diagnostic::error(code, Span::new(3, 9), "Unicode")
            },
        })
        .collect();
    let request = CompilerRequest::new(CompilerProfile::default());
    let publications =
        diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics).unwrap();
    let rendered: Vec<_> = publications
        .iter()
        .map(|(key, publication)| {
            (
                key.clone(),
                serde_json::to_value(publication).expect("diagnostic publication"),
            )
        })
        .collect();
    let range = json!({
        "start": { "line": 0, "character": 3 },
        "end": { "line": 0, "character": 6 },
    });
    assert_eq!(
        rendered,
        vec![
            (
                crate::lsp::identity::version_key(file),
                json!({ "uri": file, "version": 7, "diagnostics": [
            { "range": range, "severity": 1, "code": "first", "source": "wzi", "message": "Unicode" },
            { "range": range, "severity": 2, "code": "second", "source": "wzi", "message": "Unicode" },
        ] })
            ),
            (
                crate::lsp::identity::version_key(clean),
                json!({ "uri": clean, "diagnostics": [] })
            ),
        ]
    );
    request.try_publish().unwrap();
    drop(publications);

    let request = CompilerRequest::new(CompilerProfile::default());
    assert!(request.cancel_handle().cancel());
    assert!(matches!(
        diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn closing_a_document_clears_its_squiggles() {
    let path = scratch("lsp_close.wzi", BROKEN);
    let document = json!({ "uri": to_uri(&path) });
    let out = talk(&script(&[
        &opened(&path, BROKEN),
        &[json!({
            "jsonrpc": "2.0", "method": "textDocument/didClose",
            "params": { "textDocument": document },
        })],
        &bye(),
    ]));
    assert_eq!(
        publishes(&out, "lsp_close.wzi").expect("a publish")["params"]["diagnostics"],
        json!([])
    );
}

#[test]
fn closing_an_import_buffer_republishes_the_restored_program() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-close-import-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch directory");
    let main = root.join("main.wzi");
    let imported = root.join("numbers.wzi");
    let main_source = "import numbers\n\nfn require_int(n: Int) -> Int { n }\n\nfn main() {\n    let _ = require_int(numbers.value())\n}\n";
    std::fs::write(&main, main_source).expect("main source");
    std::fs::write(&imported, "pub fn value() -> Int { 1 }\n").expect("saved import");
    let main_uri = to_uri(&main.to_string_lossy());
    let imported_uri = to_uri(&imported.to_string_lossy());

    let out = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": main_uri,
                    "languageId": "wizzy",
                    "version": 1,
                    "text": main_source,
                },
            },
        })],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": imported_uri,
                    "languageId": "wizzy",
                    "version": 1,
                    "text": "pub fn value() -> String { \"wrong\" }\n",
                },
            },
        })],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": imported_uri } },
        })],
        &bye(),
    ]));
    let main_publications: Vec<&Value> = out
        .iter()
        .filter(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == main_uri
        })
        .collect();
    assert!(main_publications.len() >= 3, "{main_publications:?}");
    assert_eq!(
        main_publications.first().unwrap()["params"]["diagnostics"],
        json!([])
    );
    assert!(main_publications.iter().any(|publication| {
        publication["params"]["diagnostics"]
            .as_array()
            .is_some_and(|diagnostics| !diagnostics.is_empty())
    }));
    assert_eq!(
        main_publications.last().unwrap()["params"]["diagnostics"],
        json!([]),
        "closing the import must restore and republish its disk source"
    );
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn removing_an_import_clears_the_dropped_modules_diagnostics() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-dropped-import-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("scratch directory");
    let main = root.join("main.wzi");
    let imported = root.join("numbers.wzi");
    let source = "import numbers\n\nfn main() {}\n";
    std::fs::write(&main, source).expect("entry source");
    std::fs::write(&imported, "pub fn value() { print(\"x\") }\n").expect("import source");
    let imported_uri = to_uri(&imported.to_string_lossy());

    let out = talk(&script(&[
        &opened(&main.to_string_lossy(), source),
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": {
                    "uri": to_uri(&main.to_string_lossy()),
                    "version": 2,
                },
                "contentChanges": [{ "text": "fn main() {}\n" }],
            },
        })],
        &bye(),
    ]));
    let publications: Vec<_> = out
        .iter()
        .filter(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == imported_uri
        })
        .collect();
    assert!(
        publications
            .first()
            .and_then(|message| message["params"]["diagnostics"].as_array())
            .is_some_and(|diagnostics| !diagnostics.is_empty()),
        "{publications:?}"
    );
    assert_eq!(
        publications.last().expect("the dropped module is cleared")["params"]["diagnostics"],
        json!([])
    );
    std::fs::remove_dir_all(root).expect("remove scratch directory");
}

#[test]
fn editor_lifecycle_rejections_preserve_the_latest_buffer() {
    let uri = "untitled:Lifecycle";
    let document = |version| json!({ "uri": uri, "version": version });
    let out = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/formatting",
                "params": { "textDocument": { "uri": uri } },
            }),
            json!({ "jsonrpc": "2.0", "id": 20, "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "wizzy",
                        "version": 4,
                        "text": PROGRAM,
                    },
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "wizzy",
                        "version": 5,
                        "text": BROKEN,
                    },
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": document(4),
                    "contentChanges": [{ "text": BROKEN }],
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": { "uri": uri },
                    "contentChanges": [{ "text": BROKEN }],
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/formatting",
                "params": { "textDocument": { "uri": uri } },
            }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": document(5),
                    "contentChanges": [{ "text": BROKEN }],
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/formatting",
                "params": { "textDocument": { "uri": uri } },
            }),
        ],
        &bye(),
    ]));

    assert_eq!(reply(&out, 2)["error"]["code"], -32002);
    assert_eq!(reply(&out, 20)["error"]["code"], -32600);
    assert_eq!(reply(&out, 3)["result"][0]["newText"], PROGRAM);
    assert_eq!(reply(&out, 4)["result"][0]["newText"], BROKEN);
    let rejected: Vec<_> = out
        .iter()
        .filter(|message| message["method"] == "window/showMessage")
        .collect();
    assert_eq!(rejected.len(), 3, "{rejected:?}");
    let latest = out
        .iter()
        .rfind(|message| message["method"] == "textDocument/publishDiagnostics")
        .expect("latest diagnostics");
    assert_eq!(latest["params"]["version"], 5);
}
