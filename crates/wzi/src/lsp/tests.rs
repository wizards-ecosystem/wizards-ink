use std::cell::Cell;
use std::collections::HashMap;
use std::io::Cursor;

use serde::Serialize;
use serde_json::{Value, json};

use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

use crate::queries::QueryError;
use crate::serve::tests::{PROGRAM, scratch};

use super::{
    documents::diagnostic_publications, features::LspPosition, features::completion_items,
    features::definition_location, features::selected_position, features::workspace_edit,
    identity::to_uri, protocol::ClientCapabilities, transport::Cancellations,
    transport::request_failed,
};

fn request_profile(work: u64, storage: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn assert_owned_text_request_boundary(
    run: impl Fn(&CompilerRequest) -> Result<String, QueryError>,
) {
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = run(&baseline).unwrap();
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    baseline.try_publish().unwrap();

    let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
    let actual = run(&exact).unwrap();
    assert_eq!(actual, expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();
    drop(actual);

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(request_profile(work, storage));
        let error = run(&request).expect_err("a one-under owner must be refused");
        assert!(matches!(
            error,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        let QueryError::Compiler(error) = error else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        run(&cancelled),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

fn stage_changed_document(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    file: &str,
    version: i64,
) -> Result<super::documents::StagedDocumentMaps, QueryError> {
    let mut staged = super::documents::copy_document_maps(request, document_uris, versions)?;
    let key = super::identity::version_key_with_request(request, file)?;
    super::documents::insert_version_entry(request, &mut staged, key, version)?;
    Ok(staged)
}

fn stage_closed_document(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    file: &str,
) -> Result<super::documents::StagedDocumentMaps, QueryError> {
    let mut staged = super::documents::copy_document_maps(request, document_uris, versions)?;
    let key = super::identity::version_key_with_request(request, file)?;
    super::documents::remove_entry(
        request,
        &mut staged.document_uris,
        &mut staged.precharged_entries,
        &key,
    )?;
    super::documents::remove_entry(
        request,
        &mut staged.versions,
        &mut staged.precharged_entries,
        &key,
    )?;
    Ok(staged)
}

#[test]
fn reply_envelopes_have_an_exact_boundary_and_stop_before_the_result() {
    use wizc::compiler_control::{CompilerLimits, CompilerRequest};

    #[derive(Serialize)]
    struct AnswerPayload<'a> {
        answer: &'a str,
    }

    const EXPECTED: &str = r#"{"id":7,"jsonrpc":"2.0","result":{"answer":"Ã©"}}"#;
    let result = AnswerPayload { answer: "Ã©" };
    for bytes in [EXPECTED.len(), EXPECTED.len() - 1] {
        let limits = CompilerLimits {
            answer_bytes: bytes as u64,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let prepared = super::transport::prepare_reply(&request, Some(&json!(7)), &result);
        if bytes == EXPECTED.len() {
            let body = prepared.unwrap();
            assert_eq!(body, Some(EXPECTED.to_string()));
            request.try_publish().unwrap();
        } else {
            let error = prepared.unwrap_err();
            let QueryError::Compiler(error) = error else {
                panic!("the one-under reply must stop at the compiler boundary")
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.try_publish(), Err(error));
        }
    }

    struct Counted<'a>(&'a Cell<u32>);

    impl Serialize for Counted<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.set(self.0.get() + 1);
            serializer.serialize_str("unadmitted")
        }
    }

    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let visited = Cell::new(0);
    let id = json!(7);
    let result = Counted(&visited);
    let error = super::transport::prepare_json(
        &request,
        &super::transport::Reply {
            id: &id,
            jsonrpc: "2.0",
            result: &result,
        },
    )
    .unwrap_err();
    assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
    assert_eq!(visited.get(), 0);
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn typed_completion_reaches_answer_admission_and_zero_bytes_stays_sticky() {
    use crate::queries::{QueryAnswer, Service};
    use wizc::compiler_control::{CompilerLimits, CompilerRequest};

    let file = "untitled:large-completion";
    let mut source = String::from("fn main() -> Int {\n");
    for index in 0..128 {
        source.push_str(&format!("    let value{index} = {index}\n"));
    }
    source.push_str("    value127\n}\n");
    let mut service = Service::new();
    service.open_buffer(file, source).unwrap();
    let request = CompilerRequest::new(
        CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap(),
    );
    let error = service
        .call_prepared_with_request(
            &request,
            "symbols",
            &json!({ "file": file, "line": 129, "column": 4 }),
            &[],
            |answer| {
                let QueryAnswer::Symbols(symbols) = answer else {
                    panic!("symbols query returned the wrong typed answer");
                };
                assert!(symbols.len() >= 128, "{} symbols", symbols.len());
                let items =
                    completion_items(&request, symbols, &[], ClientCapabilities::default())?;
                let id = json!(7);
                super::transport::prepare_reply(
                    &request,
                    Some(&id),
                    &super::protocol::CompletionReply {
                        is_incomplete: false,
                        items: &items,
                        prefix_typability: None,
                    },
                )
            },
        )
        .unwrap_err();
    assert!(matches!(
        error,
        QueryError::Compiler(CompilerError::BudgetExceeded { .. })
    ));
    assert!(matches!(
        request.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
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
    let error = super::transport::prepare_json(
        &request,
        &super::transport::Notification {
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
    use super::{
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
    use super::{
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
    use super::{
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
    const MAIN: &str = "import shared as shared\nfn main() -> Int { shared.value() }\n";
    const ORIGINAL: &str = "pub fn value() -> Int { 1 }\n";
    const MISSING: &str = "import absent as absent\npub fn value() -> Int { absent.value() }\n";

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
    let key = super::identity::version_key(&file);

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
            let mut staged = super::documents::copy_document_maps(request, uris, versions)?;
            if !save {
                let key = super::identity::version_key_with_request(request, &file)?;
                super::documents::insert_version_entry(request, &mut staged, key, 2)?;
            }
            Ok::<_, QueryError>(staged)
        })();
        let prepared = next.and_then(|staged| {
            super::documents::prepare_documents(
                request,
                service,
                super::documents::DocumentChange::Open {
                    file: &file,
                    source: MISSING,
                },
                staged,
                super::documents::DocumentState::new(uris, versions, published),
            )
        });
        let failure = match prepared {
            Ok(_) => panic!("a reload with a missing import must fail"),
            Err(failure) => failure,
        };
        let load = matches!(&failure, QueryError::Compiler(CompilerError::Load(_)));
        let mut out = Vec::new();
        super::transport::publish_notification_failure(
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

/// Frames a script the way an editor does, runs the server, and unframes
/// what came back.
fn talk(messages: &[Value]) -> Vec<Value> {
    talk_raw(&frame(messages)).0
}

fn frame(messages: &[Value]) -> Vec<u8> {
    let mut input = Vec::new();
    for message in messages {
        let body = message.to_string();
        input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        input.extend_from_slice(body.as_bytes());
    }
    input
}

fn talk_raw(input: &[u8]) -> (Vec<Value>, bool) {
    let mut out = Vec::new();
    let ok = super::run(Cursor::new(input.to_vec()), &mut out).is_ok();
    (unframe(&out), ok)
}

fn unframe(bytes: &[u8]) -> Vec<Value> {
    let mut out = Vec::new();
    let mut rest = bytes;
    while let Some(at) = find(rest, b"\r\n\r\n") {
        let header = std::str::from_utf8(&rest[..at]).expect("utf-8 header");
        let length: usize = header
            .lines()
            .find_map(|line| line.strip_prefix("Content-Length:"))
            .and_then(|value| value.trim().parse().ok())
            .expect("a length");
        let start = at + 4;
        let body = &rest[start..start + length];
        out.push(serde_json::from_slice(body).expect("a message"));
        rest = &rest[start + length..];
    }
    out
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

fn code_action_initialize_params() -> Value {
    json!({
        "capabilities": {
            "textDocument": {
                "codeAction": {
                    "codeActionLiteralSupport": {
                        "codeActionKind": { "valueSet": ["", "quickfix"] },
                    },
                },
            },
        },
    })
}

fn opened(path: &str, text: &str) -> Vec<Value> {
    vec![
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": code_action_initialize_params(),
        }),
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": to_uri(path),
                    "languageId": "wizzy",
                    "version": 1,
                    "text": text,
                },
            },
        }),
    ]
}

fn bye() -> Vec<Value> {
    vec![
        json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]
}

fn script(parts: &[&[Value]]) -> Vec<Value> {
    let mut all = Vec::new();
    for part in parts {
        all.extend(part.iter().cloned());
    }
    all
}

fn publishes<'a>(out: &'a [Value], path: &str) -> Option<&'a Value> {
    out.iter().rfind(|m| {
        m["method"] == json!("textDocument/publishDiagnostics")
            && m["params"]["uri"]
                .as_str()
                .is_some_and(|u| u.contains(path))
    })
}

fn reply(out: &[Value], id: i64) -> Value {
    out.iter()
        .find(|m| m["id"] == json!(id))
        .unwrap_or_else(|| panic!("a reply to {id}"))
        .clone()
}

const BROKEN: &str = "fn main() {\n    print(\"hi\")\n}\n";

#[test]
fn a_cancellation_notification_is_accepted_without_a_reply() {
    let out = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": 1234 } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "$/cancelRequest", "params": { "id": 1234 } }),
        ],
        &bye(),
    ]));
    assert!(reply(&out, 1)["result"].is_object());
    assert_eq!(reply(&out, 2)["error"]["code"], -32600);
    assert!(reply(&out, 99)["result"].is_null());
    assert!(out.iter().all(|message| message["id"] != json!(1234)));
}

#[test]
fn a_cancellation_reaches_a_queued_request_or_the_one_in_flight() {
    let cancellations = Cancellations::default();
    let request =
        |id: i32| json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown", "params": {} });
    let cancel =
        |id: i32| json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": id } });

    cancellations.observe(&request(7));
    cancellations.observe(&cancel(7));
    assert!(cancellations.dequeue(&json!(7)));
    assert!(!cancellations.dequeue(&json!(7)));

    cancellations.observe(&request(8));
    assert!(!cancellations.dequeue(&json!(8)));
    let compiler = CompilerRequest::new(CompilerProfile::default());
    let in_flight = cancellations.begin(&json!(8), compiler.cancel_handle());
    cancellations.observe(&cancel(9));
    assert_eq!(compiler.poll(), Ok(()));
    cancellations.observe(&cancel(8));
    assert_eq!(compiler.poll(), Err(CompilerError::Cancelled));
    drop(in_flight);

    // A string id is a different request from the number it spells.
    let later = CompilerRequest::new(CompilerProfile::default());
    let _in_flight = cancellations.begin(&json!(8), later.cancel_handle());
    cancellations.observe(&cancel_with(json!("8")));
    assert_eq!(later.poll(), Ok(()));
    cancellations.observe(&cancel(8));
    assert_eq!(later.poll(), Err(CompilerError::Cancelled));
}

#[test]
fn cancellation_handoff_is_atomic_and_early_rejection_retires_correlation() {
    let cancellations = Cancellations::default();
    let request =
        |id: i32| json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown", "params": {} });

    cancellations.observe(&request(7));
    let queued = cancellations.queued(&json!(7));
    cancellations.observe(&cancel_with(json!(7)));
    let compiler = CompilerRequest::new(CompilerProfile::default());
    assert!(queued.begin(compiler.cancel_handle()).is_err());
    assert_eq!(compiler.poll(), Ok(()));

    cancellations.observe(&request(8));
    drop(cancellations.queued(&json!(8)));
    cancellations.observe(&cancel_with(json!(8)));
    let compiler = CompilerRequest::new(CompilerProfile::default());
    let _in_flight = cancellations.begin(&json!(8), compiler.cancel_handle());
    assert_eq!(compiler.poll(), Ok(()));
}

#[test]
fn a_cancellation_racing_retirement_never_reaches_the_next_request() {
    let cancellations = std::sync::Arc::new(Cancellations::default());
    for round in 0..256 {
        let first = CompilerRequest::new(CompilerProfile::default());
        let in_flight = cancellations.begin(&json!(round), first.cancel_handle());
        let racing = {
            let cancellations = std::sync::Arc::clone(&cancellations);
            std::thread::spawn(move || {
                cancellations.observe(&cancel_with(json!(round)));
            })
        };
        drop(in_flight);

        let next = CompilerRequest::new(CompilerProfile::default());
        let _in_flight = cancellations.begin(&json!(round + 1), next.cancel_handle());
        racing.join().expect("the reader thread");

        assert_eq!(next.poll(), Ok(()));
    }
}

/// The three orderings the racing test above explores, each held still: a
/// cancel that arrives while a request is in flight reaches that request's
/// operation; one that arrives after the request retired reaches nothing;
/// and a stale handle to a retired operation cannot reach the operation the
/// next request runs under, even when the client reuses the id.
#[test]
fn a_cancellation_after_retirement_reaches_nothing_and_a_stale_handle_reaches_nothing_new() {
    let cancellations = Cancellations::default();

    let first = CompilerRequest::new(CompilerProfile::default());
    let stale = first.cancel_handle();
    let in_flight = cancellations.begin(&json!(1), first.cancel_handle());
    cancellations.observe(&cancel_with(json!(1)));
    assert_eq!(first.poll(), Err(CompilerError::Cancelled));
    drop(in_flight);

    let second = CompilerRequest::new(CompilerProfile::default());
    cancellations.observe(&cancel_with(json!(2)));
    let in_flight = cancellations.begin(&json!(2), second.cancel_handle());
    assert_eq!(
        second.poll(),
        Ok(()),
        "a cancel before the request began reaches nothing"
    );
    drop(in_flight);
    cancellations.observe(&cancel_with(json!(2)));
    assert_eq!(
        second.poll(),
        Ok(()),
        "a cancel after retirement reaches nothing"
    );

    let third = CompilerRequest::new(CompilerProfile::default());
    let _in_flight = cancellations.begin(&json!(1), third.cancel_handle());
    assert!(!stale.cancel(), "the first operation is already stopped");
    assert_eq!(
        third.poll(),
        Ok(()),
        "a stale handle names a retired operation only"
    );
    drop(first);
    assert!(!stale.cancel());
    assert_eq!(third.poll(), Ok(()));
    cancellations.observe(&cancel_with(json!(1)));
    assert_eq!(third.poll(), Err(CompilerError::Cancelled));
}

fn cancel_with(id: Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": id } })
}

#[test]
fn a_cancelled_answer_carries_the_request_cancelled_code() {
    let mut out = Vec::new();
    request_failed(
        &mut out,
        Some(json!(4)),
        &QueryError::Compiler(CompilerError::Cancelled),
    )
    .unwrap();
    request_failed(
        &mut out,
        Some(json!(5)),
        &QueryError::Request("no such position".into()),
    )
    .unwrap();
    let out = unframe(&out);
    assert_eq!(reply(&out, 4)["error"]["code"], -32800);
    assert_eq!(
        reply(&out, 4)["error"]["data"]["code"],
        json!("compiler-cancelled")
    );
    assert_eq!(reply(&out, 5)["error"]["code"], -32803);
}

#[test]
fn no_id_query_failures_retire_active_messages_and_preserve_sticky_stops() {
    let mut out = Vec::new();
    let active = CompilerRequest::new(CompilerProfile::default());
    let failure = super::request_error(&active, format_args!("invalid notification"));
    let construction = active.usage();
    super::transport::publish_query_failed(&mut out, &active, None, failure).unwrap();
    assert!(out.is_empty());
    assert_eq!(active.usage().work, construction.work + 1);
    assert_eq!(active.try_publish(), Err(CompilerError::Invalidated));

    let sticky = CompilerRequest::new(CompilerProfile::default());
    let error = sticky.fail(CompilerError::Cancelled);
    super::transport::publish_query_failed(
        &mut out,
        &sticky,
        None,
        QueryError::Compiler(error.clone()),
    )
    .unwrap();
    assert!(out.is_empty());
    assert_eq!(sticky.try_publish(), Err(error));
}

#[test]
fn notification_failures_retire_owned_errors_and_preserve_sticky_stops() {
    let mut out = Vec::new();
    let active = CompilerRequest::new(CompilerProfile::default());
    let failure = super::request_error(&active, format_args!("invalid notification"));
    super::transport::publish_notification_failure(
        &mut out,
        &active,
        "document was not changed",
        failure,
    )
    .unwrap();
    let messages = unframe(&out);
    assert_eq!(messages[0]["method"], "window/showMessage");
    assert_eq!(
        messages[0]["params"]["message"],
        "Wizzy: document was not changed: invalid notification"
    );
    assert_eq!(active.try_publish(), Err(CompilerError::Invalidated));

    let load = CompilerRequest::new(CompilerProfile::default());
    let failure = wizc::project::LoadError::missing_buffer_with_request(&load, "main.wzi")
        .map(|error| QueryError::Compiler(CompilerError::Load(error)))
        .unwrap();
    super::transport::publish_notification_failure(
        &mut Vec::new(),
        &load,
        "document reload failed",
        failure,
    )
    .unwrap();
    assert_eq!(load.try_publish(), Err(CompilerError::Invalidated));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let failure = super::request_error(&cancelled, format_args!("invalid notification"));
    assert!(cancelled.cancel_handle().cancel());
    super::transport::publish_notification_failure(
        &mut Vec::new(),
        &cancelled,
        "document was not changed",
        failure,
    )
    .unwrap();
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::V1
    };
    let refused = CompilerRequest::new(limits.validate().unwrap());
    let failure = super::request_error(&refused, format_args!("invalid notification"));
    super::transport::publish_notification_failure(
        &mut Vec::new(),
        &refused,
        "document was not changed",
        failure,
    )
    .unwrap();
    assert!(matches!(
        refused.try_publish(),
        Err(CompilerError::BudgetExceeded { .. })
    ));
}

#[test]
fn metered_failures_keep_object_data_and_omit_string_data() {
    let mut out = Vec::new();
    let request = CompilerRequest::new(CompilerProfile::default());
    super::transport::publish_request_failed(
        &mut out,
        &request,
        Some(json!(4)),
        &QueryError::Compiler(CompilerError::Cancelled),
    )
    .unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    super::transport::publish_request_failed(
        &mut out,
        &request,
        Some(json!(5)),
        "no such position",
    )
    .unwrap();

    let out = unframe(&out);
    assert_eq!(reply(&out, 4)["error"]["code"], -32800);
    assert_eq!(
        reply(&out, 4)["error"]["data"]["code"],
        "compiler-cancelled"
    );
    assert_eq!(
        reply(&out, 4)["error"]["message"],
        "compiler operation cancelled"
    );
    assert_eq!(reply(&out, 5)["error"]["code"], -32803);
    assert!(reply(&out, 5)["error"].get("data").is_none());
    assert_eq!(reply(&out, 5)["error"]["message"], "no such position");
}

#[test]
fn initialize_announces_what_the_server_can_do() {
    let out = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ]));
    let capabilities = &out[0]["result"]["capabilities"];
    assert_eq!(capabilities["hoverProvider"], json!(true));
    assert_eq!(capabilities["definitionProvider"], json!(true));
    assert_eq!(capabilities["renameProvider"], json!(true));
    assert_eq!(capabilities["documentFormattingProvider"], json!(true));
    assert_eq!(capabilities["codeActionProvider"], json!(false));
    // Positions cross the wire in UTF-16, and the server says so.
    assert_eq!(capabilities["positionEncoding"], json!("utf-16"));

    let supported = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": code_action_initialize_params(),
        })],
        &bye(),
    ]));
    assert_eq!(
        supported[0]["result"]["capabilities"]["codeActionProvider"]["codeActionKinds"],
        json!(["quickfix"])
    );
}

#[test]
fn requests_wait_for_exactly_one_initialize() {
    let out = talk(&script(&[
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "textDocument/hover",
                "params": {},
            }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "initialize", "params": {} }),
        ],
        &bye(),
    ]));
    assert_eq!(reply(&out, 1)["error"]["code"], -32002);
    assert!(reply(&out, 2)["result"].is_object());
    assert_eq!(reply(&out, 3)["error"]["code"], -32600);
}

#[test]
fn initialize_refuses_a_position_encoding_the_server_cannot_honor() {
    let out = talk(&[
        json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "capabilities": { "general": { "positionEncodings": ["utf-8"] } },
            },
        }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "initialize", "params": {} }),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "shutdown", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]);
    assert_eq!(reply(&out, 1)["error"]["code"], -32602);
    assert!(reply(&out, 2)["result"].is_object());
}

#[test]
fn initialized_publishes_the_workspace_loaded_during_initialize() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-initialized-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project source directory");
    std::fs::write(root.join("src/main.wzi"), BROKEN).expect("broken project entry");
    let out = talk(&script(&[
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootPath": root.to_string_lossy() },
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        ],
        &bye(),
    ]));
    let diagnostics =
        publishes(&out, "main.wzi").expect("workspace diagnostics")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics");
    assert!(
        diagnostics
            .iter()
            .any(|diagnostic| diagnostic["code"] == "missing-effect"),
        "{diagnostics:?}"
    );
    std::fs::remove_dir_all(root).expect("remove scratch project");
}

#[test]
fn semantic_rename_uses_client_versions_for_open_documents() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-rename-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project directory");
    let models = root.join("src/models.wzi");
    let main = root.join("src/main.wzi");
    let models_source =
        include_str!("../../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi");
    std::fs::write(&models, models_source).expect("models source");
    std::fs::write(
        &main,
        include_str!("../../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
    )
    .expect("main source");
    let document = json!({ "uri": to_uri(&models.display().to_string()) });
    let out = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootPath": root.display().to_string(),
                "capabilities": {
                    "workspace": { "workspaceEdit": { "documentChanges": true } },
                },
            },
        })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didOpen",
            "params": {
                "textDocument": {
                    "uri": to_uri(&models.display().to_string()),
                    "languageId": "wizzy",
                    "version": 7,
                    "text": models_source,
                },
            },
        })],
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/rename",
            "params": {
                "textDocument": document,
                "position": { "line": 18, "character": 8 },
                "newName": "describe_user",
            },
        })],
        &bye(),
    ]));
    let changes = reply(&out, 2)["result"]["documentChanges"]
        .as_array()
        .expect("document changes")
        .clone();
    let diagnostics = out
        .iter()
        .rfind(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == document["uri"]
        })
        .expect("versioned diagnostics");
    assert_eq!(diagnostics["params"]["version"], 7);
    assert_eq!(changes.len(), 2, "{changes:?}");
    assert!(
        changes.iter().any(|change| {
            change["textDocument"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("models.wzi"))
                && change["textDocument"]["version"] == 7
        }),
        "{changes:?}"
    );
    assert!(
        changes.iter().any(|change| {
            change["textDocument"]["uri"]
                .as_str()
                .is_some_and(|uri| uri.ends_with("main.wzi"))
                && change["textDocument"]["version"].is_null()
        }),
        "{changes:?}"
    );
    assert!(changes.iter().any(|change| {
        change["edits"]
            .as_array()
            .is_some_and(|edits| edits.iter().any(|edit| edit["newText"] == "describe_user"))
    }));
    std::fs::remove_dir_all(root).expect("remove scratch project");
}

#[test]
fn workspace_edit_schema_errors_abort_the_whole_refactor() {
    use wizc::api::{FileRename, WorkspaceChange, WorkspaceEdits};
    use wizc::diagnostics::TextEdit;
    use wizc::span::Span;

    let path = "untitled:atomic-rename.wzi";
    let mut service = crate::queries::Service::new();
    service
        .open_buffer(path, PROGRAM.to_string())
        .expect("open buffer");
    let versions = std::collections::HashMap::new();
    let uris = std::collections::HashMap::new();
    let valid_group = || WorkspaceEdits {
        file: path.to_string(),
        revision: 0,
        edits: vec![TextEdit {
            span: Span::new(0, 2),
            replacement: "fn".to_string(),
        }],
    };
    let cases = vec![
        (
            WorkspaceChange {
                edits: vec![
                    valid_group(),
                    WorkspaceEdits {
                        file: "untitled:unknown.wzi".to_string(),
                        revision: 0,
                        edits: vec![],
                    },
                ],
                renames: vec![],
            },
            "unknown file",
        ),
        (
            WorkspaceChange {
                edits: vec![WorkspaceEdits {
                    file: path.to_string(),
                    revision: 0,
                    edits: vec![TextEdit {
                        span: Span::new(0, u32::MAX),
                        replacement: "fn".to_string(),
                    }],
                }],
                renames: vec![],
            },
            "ends outside",
        ),
        (
            WorkspaceChange {
                edits: vec![WorkspaceEdits {
                    file: path.to_string(),
                    revision: 0,
                    edits: vec![TextEdit {
                        span: Span::new(2, 1),
                        replacement: "fn".to_string(),
                    }],
                }],
                renames: vec![],
            },
            "reversed byte span",
        ),
        (
            WorkspaceChange {
                edits: vec![WorkspaceEdits {
                    file: path.to_string(),
                    revision: 1,
                    edits: vec![],
                }],
                renames: vec![],
            },
            "stale revision",
        ),
        (
            WorkspaceChange {
                edits: vec![WorkspaceEdits {
                    file: path.to_string(),
                    revision: 0,
                    edits: vec![
                        TextEdit {
                            span: Span::new(0, 2),
                            replacement: "fn".to_string(),
                        },
                        TextEdit {
                            span: Span::new(1, 3),
                            replacement: "xx".to_string(),
                        },
                    ],
                }],
                renames: vec![],
            },
            "overlap",
        ),
        (
            WorkspaceChange {
                edits: vec![valid_group(), valid_group()],
                renames: vec![],
            },
            "more than one edit group",
        ),
    ];
    for (change, expected) in cases {
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = workspace_edit(
            &request,
            &service,
            &versions,
            &uris,
            ClientCapabilities::default(),
            &change,
        )
        .err()
        .expect("invalid compiler output must abort the rename");
        assert!(error.to_string().contains(expected), "{error:?}");
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();
    }

    let malformed_rename = WorkspaceChange {
        edits: vec![valid_group()],
        renames: vec![FileRename {
            old_file: "untitled:unknown.wzi".to_string(),
            new_file: "untitled:new.wzi".to_string(),
            revision: 0,
        }],
    };
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = workspace_edit(
        &request,
        &service,
        &versions,
        &uris,
        ClientCapabilities {
            document_changes: true,
            rename_files: true,
            ..ClientCapabilities::default()
        },
        &malformed_rename,
    )
    .err()
    .expect("an unknown file operation must abort the rename");
    assert!(error.to_string().contains("unknown file"), "{error:?}");
    crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn contextual_workspace_errors_have_exact_and_abnormal_retirement_boundaries() {
    use wizc::api::{FileRename, WorkspaceChange, WorkspaceEdits};

    let service = crate::queries::Service::new();
    let versions = std::collections::HashMap::new();
    let uris = std::collections::HashMap::new();
    let cases = [
        (
            WorkspaceChange {
                edits: vec![WorkspaceEdits {
                    file: "untitled:unknown-edit.wzi".to_string(),
                    revision: 0,
                    edits: Vec::new(),
                }],
                renames: Vec::new(),
            },
            ClientCapabilities::default(),
            "rename edit group refers to unknown file",
        ),
        (
            WorkspaceChange {
                edits: Vec::new(),
                renames: vec![FileRename {
                    old_file: "untitled:unknown-rename.wzi".to_string(),
                    new_file: "untitled:new.wzi".to_string(),
                    revision: 0,
                }],
            },
            ClientCapabilities {
                document_changes: true,
                rename_files: true,
                ..ClientCapabilities::default()
            },
            "file rename refers to unknown file",
        ),
    ];

    for (change, capabilities, expected) in cases {
        let run = |request: &CompilerRequest| {
            let error = workspace_edit(request, &service, &versions, &uris, capabilities, &change)
                .err()
                .expect("the unknown document must be rejected");
            if matches!(&error, QueryError::Request(_)) {
                assert!(error.to_string().contains(expected), "{error:?}");
            }
            crate::queries::prepare_query_error(request, error, |_| Ok(()))
        };

        let measured = CompilerRequest::new(CompilerProfile::default());
        run(&measured).unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
        run(&exact).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for (work, storage) in [
            (usage.work - 1, usage.storage),
            (usage.work, usage.storage - 1),
        ] {
            let refused = CompilerRequest::new(request_profile(work, storage));
            let error = run(&refused).unwrap_err();
            assert!(matches!(
                error,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            let QueryError::Compiler(error) = error else {
                panic!("one-under contextual error was not a compiler refusal")
            };
            assert_eq!(refused.try_publish(), Err(error));
        }
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let original = crate::queries::request_error(&cancelled, format_args!("unknown file"));
    let before = cancelled.usage();
    assert!(cancelled.cancel_handle().cancel());
    let error = super::features::contextualize_request_error(
        &cancelled,
        original,
        format_args!("contextual unknown file"),
    );
    assert_eq!(error, QueryError::Compiler(CompilerError::Cancelled));
    assert_eq!(cancelled.usage(), before);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn baseline_workspace_edits_have_exact_work_and_storage_boundaries() {
    use wizc::api::{WorkspaceChange, WorkspaceEdits};
    use wizc::compiler_control::{CompilerError, CompilerLimits};
    use wizc::diagnostics::TextEdit;
    use wizc::span::Span;

    let file = "untitled:budgeted-workspace-edit.wzi";
    let source = "fn main() {}\n";
    let mut service = crate::queries::Service::new();
    service.open_buffer(file, source.to_string()).unwrap();
    let versions = std::collections::HashMap::new();
    let uris = std::collections::HashMap::new();
    let change = WorkspaceChange {
        edits: vec![WorkspaceEdits {
            file: file.to_string(),
            revision: 0,
            edits: vec![TextEdit {
                span: Span::new(0, 2),
                replacement: "fn".to_string(),
            }],
        }],
        renames: vec![],
    };
    let run = |request: &CompilerRequest| {
        workspace_edit(
            request,
            &service,
            &versions,
            &uris,
            ClientCapabilities::default(),
            &change,
        )
    };

    let request = CompilerRequest::new(CompilerProfile::default());
    let edit = run(&request).unwrap();
    let expected = serde_json::to_value(&edit).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(
        expected["changes"][file][0]["newText"],
        serde_json::Value::String("fn".to_string())
    );
    request.try_publish().unwrap();
    drop(edit);

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    let edit = run(&request).unwrap();
    assert_eq!(serde_json::to_value(&edit).unwrap(), expected);
    assert_eq!(request.usage(), usage);
    request.try_publish().unwrap();
    drop(edit);

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&request)
            .err()
            .expect("a one-under request must refuse the edit");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(service.sessions().count(), 1);
        assert_eq!(
            service.session_of(file).unwrap().source(file).unwrap(),
            Some(source)
        );
        assert_eq!(
            run(&request).err().expect("the refusal must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        run(&cancelled),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn baseline_clients_receive_the_changes_form_of_workspace_edit() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-baseline-rename-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project directory");
    let path = root.join("src/main.wzi");
    std::fs::write(&path, PROGRAM).expect("project entry");
    let uri = to_uri(&path.to_string_lossy());
    let out = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": { "rootPath": root.to_string_lossy() },
        })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/rename",
            "params": {
                "textDocument": { "uri": uri },
                "position": { "line": 5, "character": 18 },
                "newName": "triple",
            },
        })],
        &bye(),
    ]));
    let answer = reply(&out, 2);
    let edit = &answer["result"];
    assert!(edit["documentChanges"].is_null(), "{edit}");
    let changes = edit["changes"]
        .as_object()
        .unwrap_or_else(|| panic!("baseline changes: {answer}"));
    assert!(changes.contains_key(&uri), "{changes:?}");
    assert!(
        changes[&uri]
            .as_array()
            .is_some_and(|edits| edits.iter().any(|edit| edit["newText"] == "triple"))
    );
    std::fs::remove_dir_all(root).expect("remove scratch project");
}

#[test]
fn module_rename_includes_lsp_rename_file() {
    let root = std::env::temp_dir().join(format!(
        "wzi-lsp-module-rename-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project directory");
    let models = root.join("src/models.wzi");
    std::fs::write(
        &models,
        include_str!("../../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi"),
    )
    .expect("models source");
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!("../../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
    )
    .expect("main source");
    let out = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootPath": root.display().to_string(),
                "capabilities": {
                    "workspace": {
                        "workspaceEdit": {
                            "documentChanges": true,
                            "resourceOperations": ["rename"],
                        },
                    },
                },
            },
        })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/rename",
            "params": {
                "textDocument": { "uri": to_uri(&models.display().to_string()) },
                "position": { "line": 0, "character": 0 },
                "newName": "entities",
            },
        })],
        &bye(),
    ]));
    let changes = reply(&out, 2)["result"]["documentChanges"]
        .as_array()
        .expect("document changes")
        .clone();
    let rename = changes
        .iter()
        .find(|change| change["kind"] == "rename")
        .expect("RenameFile");
    assert!(rename["oldUri"].as_str().unwrap().ends_with("models.wzi"));
    assert!(rename["newUri"].as_str().unwrap().ends_with("entities.wzi"));

    let unsupported = talk(&script(&[
        &[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "initialize",
            "params": {
                "rootPath": root.display().to_string(),
                "capabilities": {
                    "workspace": { "workspaceEdit": { "documentChanges": true } },
                },
            },
        })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/rename",
            "params": {
                "textDocument": { "uri": to_uri(&models.display().to_string()) },
                "position": { "line": 0, "character": 0 },
                "newName": "entities",
            },
        })],
        &bye(),
    ]));
    assert_eq!(reply(&unsupported, 2)["error"]["code"], -32803);

    let mut service = crate::queries::Service::new();
    service
        .call("open", &json!({ "root": root.display().to_string() }))
        .expect("project opens");
    let params = json!({
        "textDocument": { "uri": to_uri(&models.display().to_string()) },
        "position": { "line": 0, "character": 0 },
        "newName": "entities",
    });
    let request = CompilerRequest::new(CompilerProfile::default());
    let change = super::features::rename_at(&request, &service, &params).expect("module rename");
    let mut output = Vec::new();
    super::transport::publish_temporary_reply(
        &mut output,
        &request,
        Some(json!(2)),
        change,
        |change, id| {
            let edit = workspace_edit(
                &request,
                &service,
                &HashMap::new(),
                &HashMap::new(),
                ClientCapabilities {
                    document_changes: true,
                    ..ClientCapabilities::default()
                },
                change,
            )?;
            super::transport::prepare_reply(&request, id, &edit)
        },
    )
    .unwrap();
    let output = unframe(&output);
    assert_eq!(reply(&output, 2)["error"]["code"], -32803);
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    std::fs::remove_dir_all(root).expect("remove scratch project");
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
    let entry = "import numbers as numbers\n\nfn main() {\n    let _ = numbers.value()\n}\n";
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
fn positions_and_ranges_are_utf16() {
    // `tag` sits at UTF-16 character 26 and byte column 32: three astral
    // emoji ahead of it count two units each and four bytes each.
    let source = "fn main() uses io {\n    let tag = 1\n    let xs = [\"🎉🎉🎉\", \"{tag}\"]\n    print(\"{xs}\")\n}\n";
    let path = scratch("lsp_wide.wzi", source);
    let document = json!({ "uri": to_uri(&path) });
    let out = talk(&script(&[
        &opened(&path, source),
        &[json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/definition",
            "params": { "textDocument": document, "position": { "line": 2, "character": 26 } },
        })],
        &bye(),
    ]));
    let found = reply(&out, 2);
    assert_eq!(
        found["result"]["range"]["start"]["line"],
        json!(1),
        "{found}"
    );
}

#[test]
fn a_position_between_utf16_surrogates_is_not_reinterpreted() {
    let path = "untitled:utf16-boundary.wzi";
    let source = "fn main() {\n    let xs = [\"🎉\"]\n}\n";
    let mut service = crate::queries::Service::new();
    service
        .open_buffer(path, source.to_string())
        .expect("open buffer");

    let position = LspPosition {
        path: path.to_string(),
        line: 1,
        character: 16,
    };
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = match selected_position(&request, &service, &position) {
        Ok(_) => panic!("a position inside a UTF-16 surrogate pair must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(&error, QueryError::Request(_)));
    crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
    request.try_publish().unwrap();

    let out = talk(&script(&[
        &opened(path, source),
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": path },
                "position": { "line": 1, "character": 16 },
            },
        })],
        &bye(),
    ]));
    assert_eq!(reply(&out, 2)["error"]["code"], -32602);
}

#[test]
fn invalid_typed_query_locations_never_become_plausible_editor_answers() {
    use crate::queries::QueryError;
    use wizc::api::FileDiagnostic;
    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
    use wizc::diagnostics::Severity;

    let path = "untitled:query-schema.wzi";
    let mut service = crate::queries::Service::new();
    service
        .open_buffer(path, PROGRAM.to_string())
        .expect("open buffer");
    let uris = std::collections::HashMap::new();
    let versions = std::collections::HashMap::new();

    let definition_request = CompilerRequest::new(CompilerProfile::default());
    let error = match definition_location(
        &definition_request,
        &service,
        &uris,
        &wizc::api::Location {
            file: path.to_string(),
            span: wizc::span::Span::new(0, u32::MAX),
            start: wizc::api::At { line: 0, column: 0 },
            end: wizc::api::At { line: 0, column: 0 },
        },
    ) {
        Ok(_) => panic!("an invalid definition span must be rejected"),
        Err(error) => error,
    };
    let QueryError::Compiler(error) = error else {
        panic!("an invalid compiler location must remain a compiler failure")
    };
    assert_eq!(error, CompilerError::Invalidated);
    assert_eq!(definition_request.try_publish(), Err(error));

    let diagnostic = |code, severity, end, message| FileDiagnostic {
        file: path.to_string(),
        start: wizc::api::At { line: 0, column: 0 },
        end: wizc::api::At { line: 0, column: 0 },
        diagnostic: wizc::diagnostics::Diagnostic {
            severity,
            ..wizc::diagnostics::Diagnostic::error(code, wizc::span::Span::new(0, end), message)
        },
    };
    let diagnostics = [
        diagnostic("first", Severity::Error, 2, "valid before the bad entry"),
        diagnostic("second", Severity::Warning, u32::MAX, "outside the source"),
    ];
    let request = CompilerRequest::new(CompilerProfile::default());
    assert!(matches!(
        diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics),
        Err(QueryError::Compiler(CompilerError::Invalidated))
    ));
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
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
    let uris =
        std::collections::HashMap::from([(super::identity::version_key(file), file.to_string())]);
    let versions = std::collections::HashMap::from([(super::identity::version_key(file), 7)]);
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
                super::identity::version_key(file),
                json!({ "uri": file, "version": 7, "diagnostics": [
            { "range": range, "severity": 1, "code": "first", "source": "wzi", "message": "Unicode" },
            { "range": range, "severity": 2, "code": "second", "source": "wzi", "message": "Unicode" },
        ] })
            ),
            (
                super::identity::version_key(clean),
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
fn completion_fields_follow_the_clients_declared_capabilities() {
    use wizc::api::{Fit, Symbol, SymbolKind};

    let symbols = [
        Symbol {
            name: "answer".to_string(),
            kind: SymbolKind::Constant,
            ty: None,
            assignable: false,
            required: vec![],
            callable: None,
            declared_at: None,
        },
        Symbol {
            name: "Point".to_string(),
            kind: SymbolKind::Struct,
            ty: Some("Point".to_string()),
            assignable: false,
            required: vec![],
            callable: None,
            declared_at: None,
        },
    ];
    let ranked = [Fit {
        text: "answer".to_string(),
        kind: "exact",
        ty: "Int".to_string(),
        required: vec![],
        callable: None,
    }];
    let request = CompilerRequest::new(CompilerProfile::default());
    let baseline =
        completion_items(&request, &symbols, &ranked, ClientCapabilities::default()).unwrap();
    assert_eq!(baseline[0].kind, 12);
    assert_eq!(baseline[1].kind, 7);
    assert!(baseline[0].detail.is_none());
    assert!(baseline[0].preselect.is_none());

    let extended = completion_items(
        &request,
        &symbols,
        &ranked,
        ClientCapabilities {
            completion_preselect: true,
            completion_kind_mask: u32::MAX,
            ..ClientCapabilities::default()
        },
    )
    .unwrap();
    assert_eq!(extended[0].kind, 21);
    assert_eq!(extended[1].kind, 22);
    assert_eq!(extended[0].preselect, Some(true));

    let vendor_extended = ClientCapabilities::from_initialize(&json!({
        "capabilities": {
            "textDocument": {
                "completion": {
                    "completionItemKind": { "valueSet": [0, 21, 118115] },
                },
            },
        },
    }))
    .expect("completion kinds are an extensible LSP enumeration");
    let items = completion_items(&request, &symbols, &[], vendor_extended).unwrap();
    assert_eq!(items[0].kind, 21);
    assert_eq!(items[1].kind, 7);
    request.try_publish().unwrap();

    assert!(
        ClientCapabilities::from_initialize(&code_action_initialize_params())
            .expect("code action literals are negotiated")
            .code_action_literals
    );

    for params in [
        json!({
            "capabilities": {
                "textDocument": {
                    "completion": { "completionItem": { "preselectSupport": "yes" } },
                },
            },
        }),
        json!({
            "capabilities": {
                "textDocument": {
                    "completion": {
                        "completionItemKind": { "valueSet": [2147483648_u64] },
                    },
                },
            },
        }),
        json!({
            "capabilities": {
                "textDocument": { "codeAction": true },
            },
        }),
        json!({
            "capabilities": {
                "textDocument": {
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": {},
                        },
                    },
                },
            },
        }),
        json!({
            "capabilities": {
                "textDocument": {
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": { "valueSet": [1] },
                        },
                    },
                },
            },
        }),
    ] {
        assert!(ClientCapabilities::from_initialize(&params).is_err());
    }
}

#[test]
fn initialize_projection_has_exact_request_boundaries() {
    use wizc::compiler_control::{CompilerLimits, CompilerUsage};

    let project = std::env::temp_dir().join(format!(
        "wzi-lsp-initialize-boundary-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(project.join("src")).expect("project source directory");
    std::fs::write(project.join("src/main.wzi"), PROGRAM).expect("project entry");
    let root_uri = to_uri(&project.to_string_lossy());
    let params = json!({
        "rootUri": root_uri,
        "capabilities": {
            "general": { "positionEncodings": ["utf-8", "utf-16"] },
            "workspace": {
                "workspaceEdit": {
                    "documentChanges": true,
                    "resourceOperations": ["create", "rename"],
                },
            },
            "textDocument": {
                "codeAction": {
                    "codeActionLiteralSupport": {
                        "codeActionKind": { "valueSet": ["", "quickfix"] },
                    },
                },
                "completion": {
                    "completionItem": { "preselectSupport": true },
                    "completionItemKind": { "valueSet": [1, 7, 21, 118115] },
                },
            },
        },
    });
    let run = |request: &CompilerRequest, service: &mut crate::queries::Service| {
        let capabilities = ClientCapabilities::from_initialize_with_request(request, &params)?;
        let root = super::identity::root_path_with_request(request, &params)?
            .expect("the fixture declares a root");
        let id = json!(7);
        let result = super::protocol::initialize_result(capabilities);
        let (response, warning) =
            super::prepare_initialize(request, service, Some(&root), Some(&id), &result)?;
        Ok::<_, QueryError>((
            (
                capabilities.document_changes,
                capabilities.rename_files,
                capabilities.code_action_literals,
                capabilities.completion_preselect,
                capabilities.completion_kind_mask,
            ),
            root,
            response.expect("initialize request response"),
            warning,
        ))
    };

    let mut service = crate::queries::Service::new();
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = run(&baseline, &mut service).unwrap();
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert!(usage.answer_bytes > 0);
    assert_eq!(service.sessions().count(), 1);
    assert!(!baseline.cancel_handle().cancel());
    assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

    let profile = |work, storage, answer_bytes| {
        CompilerLimits {
            work,
            storage,
            answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let mut service = crate::queries::Service::new();
    let exact = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
    assert_eq!(run(&exact, &mut service).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    assert_eq!(service.sessions().count(), 1);
    assert!(!exact.cancel_handle().cancel());
    assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

    for (work, storage, answer_bytes) in [
        (
            usage.work - 1,
            CompilerLimits::V1.storage,
            CompilerLimits::V1.answer_bytes,
        ),
        (
            CompilerLimits::V1.work,
            usage.storage - 1,
            CompilerLimits::V1.answer_bytes,
        ),
        (
            CompilerLimits::V1.work,
            CompilerLimits::V1.storage,
            usage.answer_bytes - 1,
        ),
    ] {
        let mut service = crate::queries::Service::new();
        let request = CompilerRequest::new(profile(work, storage, answer_bytes));
        let failure = run(&request, &mut service).expect_err("initialization must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            run(&request, &mut service).expect_err("failure must be sticky"),
            failure
        );
        assert_eq!(service.sessions().count(), 0);
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let mut service = crate::queries::Service::new();
    let cancelled = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        run(&cancelled, &mut service),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(service.sessions().count(), 0);
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    std::fs::remove_dir_all(project).expect("remove scratch project");
}

#[test]
fn initialize_recovers_from_root_load_errors_at_exact_boundaries() {
    use wizc::compiler_control::{CompilerLimits, CompilerUsage};

    let project = std::env::temp_dir().join(format!(
        "wzi-lsp-initialize-load-error-{}-{}",
        std::process::id(),
        std::thread::current()
            .name()
            .unwrap_or("test")
            .replace("::", "_")
    ));
    let _ = std::fs::remove_dir_all(&project);
    std::fs::create_dir_all(&project).expect("empty project directory");
    let root = project.display().to_string();
    let id = json!(7);
    let result = json!({ "capabilities": {} });
    let run = |request: &CompilerRequest, service: &mut crate::queries::Service| {
        super::prepare_initialize(request, service, Some(&root), Some(&id), &result)
    };

    let mut service = crate::queries::Service::new();
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = run(&baseline, &mut service).expect("load error becomes a warning");
    let usage = baseline.usage();
    assert!(expected.0.is_some());
    assert!(
        expected
            .1
            .as_deref()
            .is_some_and(|warning| warning.contains("workspace was not loaded")
                && warning.contains("no .wzi files"))
    );
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert!(usage.answer_bytes > 0);
    assert_eq!(service.sessions().count(), 0);
    assert!(!baseline.cancel_handle().cancel());
    assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

    let profile = |work, storage, answer_bytes| {
        CompilerLimits {
            work,
            storage,
            answer_bytes,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let mut service = crate::queries::Service::new();
    let exact = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
    assert_eq!(
        run(&exact, &mut service).expect("exact request succeeds"),
        expected
    );
    assert_eq!(exact.usage(), usage);
    assert_eq!(service.sessions().count(), 0);
    assert!(!exact.cancel_handle().cancel());
    assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

    for (work, storage, answer_bytes) in [
        (
            usage.work - 1,
            CompilerLimits::V1.storage,
            CompilerLimits::V1.answer_bytes,
        ),
        (
            CompilerLimits::V1.work,
            usage.storage - 1,
            CompilerLimits::V1.answer_bytes,
        ),
        (
            CompilerLimits::V1.work,
            CompilerLimits::V1.storage,
            usage.answer_bytes - 1,
        ),
    ] {
        let mut service = crate::queries::Service::new();
        let request = CompilerRequest::new(profile(work, storage, answer_bytes));
        let failure = run(&request, &mut service).expect_err("one-under request is refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(
            run(&request, &mut service).expect_err("failure is sticky"),
            failure
        );
        assert_eq!(service.sessions().count(), 0);
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let mut service = crate::queries::Service::new();
    let cancelled = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
    assert!(cancelled.cancel_handle().cancel());
    assert_eq!(
        run(&cancelled, &mut service),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    );
    assert_eq!(service.sessions().count(), 0);
    assert_eq!(cancelled.usage(), CompilerUsage::default());
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let terminal = CompilerRequest::new(CompilerProfile::default());
    let error = match wizc::api::Session::open_project_with_request(&terminal, &project) {
        Ok(_) => panic!("ordinary project loads must remain terminal"),
        Err(error) => error,
    };
    assert!(matches!(error, CompilerError::Load(_)));
    assert_eq!(terminal.poll(), Err(error.clone()));
    assert_eq!(terminal.try_publish(), Err(error));

    std::fs::remove_dir_all(project).expect("remove scratch project");
}

#[test]
fn request_arithmetic_overflow_is_a_sticky_compiler_failure() {
    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        super::metering::request_capacity(&request, usize::MAX, 1),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        super::metering::request_work_sum(&request, u64::MAX, 1),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

    let request = CompilerRequest::new(CompilerProfile::default());
    assert_eq!(
        super::metering::request_work_product(&request, u64::MAX, 2),
        Err(CompilerError::AllocationFailed)
    );
    assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
    assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));
}

#[test]
fn completion_projection_has_exact_work_and_storage_boundaries() {
    use wizc::api::{Fit, Symbol, SymbolKind};
    use wizc::compiler_control::CompilerLimits;

    let symbols = [Symbol {
        name: "answer".to_string(),
        kind: SymbolKind::Constant,
        ty: Some("Int".to_string()),
        assignable: false,
        required: vec![],
        callable: None,
        declared_at: None,
    }];
    let ranked = [Fit {
        text: "answer()".to_string(),
        kind: "exact",
        ty: "Int".to_string(),
        required: vec![],
        callable: None,
    }];
    let run = |request: &CompilerRequest| {
        completion_items(request, &symbols, &ranked, ClientCapabilities::default())
    };
    let baseline = CompilerRequest::new(CompilerProfile::default());
    let items = run(&baseline).unwrap();
    let expected = serde_json::to_value(&items).unwrap();
    let usage = baseline.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    baseline.try_publish().unwrap();

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let exact = CompilerRequest::new(profile(usage.work, usage.storage));
    let items = run(&exact).unwrap();
    assert_eq!(serde_json::to_value(&items).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for (work, storage) in [
        (0, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, 0),
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&request).err().expect("projection must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert!(request.usage().work <= work);
        assert!(request.usage().storage <= storage);
        assert_eq!(run(&request).err(), Some(failure.clone()));
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        run(&cancelled),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
}

fn fitting_owner_boundary(warm: bool) {
    const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";
    let file = "untitled:owned-fits";
    let mut service = crate::queries::Service::new();
    service.open_buffer(file, HALF.to_string()).unwrap();
    let position = LspPosition {
        path: file.to_string(),
        line: 11,
        character: 21,
    };
    let make_service = || {
        let mut service = crate::queries::Service::new();
        service.open_buffer(file, HALF.to_string()).unwrap();
        service
    };
    let run = |service: &crate::queries::Service, request: &CompilerRequest| {
        super::features::fitting(request, service, &position)
    };
    let warmup = CompilerRequest::new(CompilerProfile::default());
    if warm {
        assert!(!run(&service, &warmup).unwrap().is_empty());
        warmup.try_publish().unwrap();
    }

    let measured = CompilerRequest::new(CompilerProfile::default());
    let fits = run(&service, &measured).unwrap();
    let expected = serde_json::to_value(&fits).unwrap();
    assert!(!fits.is_empty());
    let usage = measured.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    measured.try_publish().unwrap();

    let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
    let cold_exact = (!warm).then(make_service);
    let exact_service = cold_exact.as_ref().unwrap_or(&service);
    let fits = run(exact_service, &exact).unwrap();
    assert_eq!(serde_json::to_value(&fits).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    exact.try_publish().unwrap();

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(request_profile(work, storage));
        let cold_refusal = (!warm).then(make_service);
        let refusal_service = cold_refusal.as_ref().unwrap_or(&service);
        let failure = match run(refusal_service, &request) {
            Ok(_) => panic!("a one-under fitting query must be refused"),
            Err(failure) => failure,
        };
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(run(refusal_service, &request).err(), Some(failure.clone()));
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let cold_cancelled = (!warm).then(make_service);
    let cancelled_service = cold_cancelled.as_ref().unwrap_or(&service);
    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    assert!(matches!(
        run(cancelled_service, &cancelled),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    for observed in [&service, exact_service, cancelled_service] {
        let inspect = CompilerRequest::new(CompilerProfile::default());
        let session = observed.for_file_with_request(&inspect, file).unwrap();
        assert_eq!(session.source(file).unwrap(), Some(HALF));
    }
}

#[test]
fn fitting_retires_the_hole_while_transferring_fits_at_exact_boundaries() {
    fitting_owner_boundary(false);
}

#[test]
fn warm_fitting_retires_the_hole_while_transferring_fits_at_exact_boundaries() {
    fitting_owner_boundary(true);
}

#[test]
fn projected_query_owners_retire_before_lsp_publication() {
    const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";

    fn assert_boundary(
        make_service: impl Fn() -> crate::queries::Service,
        run: impl Fn(&crate::queries::Service, &CompilerRequest) -> Vec<u8>,
    ) {
        for warm in [false, true] {
            let service = make_service();
            let warmup = CompilerRequest::new(CompilerProfile::default());
            if warm {
                let out = run(&service, &warmup);
                assert!(reply(&unframe(&out), 7)["result"].is_object());
                assert_eq!(warmup.try_publish(), Err(CompilerError::Invalidated));
            }
            let measured = CompilerRequest::new(CompilerProfile::default());
            let expected = run(&service, &measured);
            assert!(reply(&unframe(&expected), 7)["result"].is_object());
            let usage = measured.usage();
            assert!(usage.work > 0);
            assert!(usage.storage > 0);
            assert_eq!(measured.try_publish(), Err(CompilerError::Invalidated));

            let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
            let cold_exact = (!warm).then(&make_service);
            let exact_service = cold_exact.as_ref().unwrap_or(&service);
            assert_eq!(run(exact_service, &exact), expected);
            assert_eq!(exact.usage(), usage);
            assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

            for (work, storage) in [
                (usage.work - 1, CompilerLimits::V1.storage),
                (CompilerLimits::V1.work, usage.storage - 1),
            ] {
                let request = CompilerRequest::new(request_profile(work, storage));
                let cold_refusal = (!warm).then(&make_service);
                let refusal_service = cold_refusal.as_ref().unwrap_or(&service);
                let bytes = run(refusal_service, &request);
                let out = unframe(&bytes);
                assert_eq!(run(refusal_service, &request), bytes);
                assert!(reply(&out, 7)["error"].is_object());
                assert!(matches!(
                    request.try_publish(),
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }

            let cold_cancelled = (!warm).then(&make_service);
            let cancelled_service = cold_cancelled.as_ref().unwrap_or(&service);
            let cancelled = CompilerRequest::new(CompilerProfile::default());
            assert!(cancelled.cancel_handle().cancel());
            let out = unframe(&run(cancelled_service, &cancelled));
            assert_eq!(reply(&out, 7)["error"]["code"], -32800);
            assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
        }
    }

    let file = "untitled:projected-query-owners";
    let mut service = crate::queries::Service::new();
    service.open_buffer(file, PROGRAM.to_string()).unwrap();
    let position = LspPosition {
        path: file.to_string(),
        line: 5,
        character: 17,
    };
    assert_boundary(
        || {
            let mut service = crate::queries::Service::new();
            service.open_buffer(file, PROGRAM.to_string()).unwrap();
            service
        },
        |service, request| {
            let found =
                selected_position(request, service, &position).and_then(|(session, offset)| {
                    session
                        .hover_with_request(request, &position.path, offset)
                        .map_err(QueryError::from)
                });
            let mut out = Vec::new();
            match found {
                Ok(Some(hover)) => super::transport::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    hover,
                    |hover, id| {
                        super::transport::prepare_reply(
                            request,
                            id,
                            &super::protocol::HoverReply {
                                contents: super::protocol::MarkupContent {
                                    kind: "markdown",
                                    value: super::protocol::HoverText(hover),
                                },
                            },
                        )
                    },
                )
                .unwrap(),
                Ok(None) => {
                    super::transport::publish_reply(&mut out, request, Some(json!(7)), ()).unwrap()
                }
                Err(error) => {
                    super::transport::publish_query_failed(&mut out, request, Some(json!(7)), error)
                        .unwrap()
                }
            }
            out
        },
    );

    let uris = HashMap::new();
    assert_boundary(
        || {
            let mut service = crate::queries::Service::new();
            service.open_buffer(file, PROGRAM.to_string()).unwrap();
            service
        },
        |service, request| {
            let found =
                selected_position(request, service, &position).and_then(|(session, offset)| {
                    session
                        .definition_with_request(request, &position.path, offset)
                        .map_err(QueryError::from)
                });
            let mut out = Vec::new();
            match found {
                Ok(Some(location)) => super::transport::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    location,
                    |location, id| {
                        let reply = definition_location(request, service, &uris, location)?;
                        super::transport::prepare_reply(request, id, &reply)
                    },
                )
                .unwrap(),
                Ok(None) => {
                    super::transport::publish_reply(&mut out, request, Some(json!(7)), ()).unwrap()
                }
                Err(error) => {
                    super::transport::publish_query_failed(&mut out, request, Some(json!(7)), error)
                        .unwrap()
                }
            }
            out
        },
    );

    let completion_file = "untitled:projected-completion-owners";
    let completion_position = LspPosition {
        path: completion_file.to_string(),
        line: 11,
        character: 21,
    };
    assert_boundary(
        || {
            let mut service = crate::queries::Service::new();
            service
                .open_buffer(completion_file, HALF.to_string())
                .unwrap();
            service
        },
        |completion_service, request| {
            let owners =
                super::features::fitting(request, completion_service, &completion_position)
                    .and_then(|ranked| {
                        let symbols =
                            selected_position(request, completion_service, &completion_position)
                                .and_then(|(session, offset)| {
                                    session
                                        .symbols_with_request(
                                            request,
                                            &completion_position.path,
                                            offset,
                                        )
                                        .map_err(QueryError::from)
                                });
                        match symbols {
                            Ok(symbols) => Ok(super::features::CompletionOwners {
                                symbols,
                                ranked,
                                prefix: None,
                            }),
                            Err(error) => ranked
                                .retire_with_request(request)
                                .map_err(QueryError::from)
                                .and(Err(error)),
                        }
                    });
            let mut out = Vec::new();
            match owners {
                Ok(owners) => super::transport::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    owners,
                    |owners, id| {
                        let items = completion_items(
                            request,
                            &owners.symbols,
                            &owners.ranked,
                            ClientCapabilities::default(),
                        )?;
                        super::transport::prepare_reply(
                            request,
                            id,
                            &super::protocol::CompletionReply {
                                is_incomplete: false,
                                items: &items,
                                prefix_typability: None,
                            },
                        )
                    },
                )
                .unwrap(),
                Err(error) => super::transport::publish_query_request_failed(
                    &mut out,
                    request,
                    Some(json!(7)),
                    error,
                )
                .unwrap(),
            }
            out
        },
    );

    let request = CompilerRequest::new(CompilerProfile::default());
    let location = selected_position(&request, &service, &position)
        .and_then(|(session, offset)| {
            session
                .definition_with_request(&request, &position.path, offset)
                .map_err(QueryError::from)
        })
        .unwrap()
        .expect("the call has a definition");
    let mut out = Vec::new();
    super::transport::publish_temporary_reply(
        &mut out,
        &request,
        Some(json!(7)),
        location,
        |location, id| {
            let empty = crate::queries::Service::new();
            let reply = definition_location(&request, &empty, &HashMap::new(), location)?;
            super::transport::prepare_reply(&request, id, &reply)
        },
    )
    .unwrap();
    assert_eq!(reply(&unframe(&out), 7)["error"]["code"], -32803);
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn code_action_owners_have_exact_and_abnormal_boundaries() {
    let file = "untitled:owned-code-action";
    let mut service = crate::queries::Service::new();
    service.open_buffer(file, BROKEN.to_string()).unwrap();
    let uris = HashMap::from([(super::identity::version_key(file), file.to_string())]);
    let params = json!({
        "textDocument": { "uri": file },
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 0 },
        },
        "context": { "diagnostics": [] },
    });
    let run = |request: &CompilerRequest, params: &Value| {
        let mut out = Vec::new();
        match super::features::code_actions(request, &service, &uris, params) {
            Ok(actions) => {
                super::transport::publish_reply(&mut out, request, Some(json!(2)), &actions)
                    .unwrap()
            }
            Err(error) => {
                super::transport::publish_query_failed(&mut out, request, Some(json!(2)), error)
                    .unwrap()
            }
        }
        out
    };

    let baseline = CompilerRequest::new(CompilerProfile::default());
    let expected = run(&baseline, &params);
    let usage = baseline.usage();
    assert!(
        !reply(&unframe(&expected), 2)["result"]
            .as_array()
            .unwrap()
            .is_empty()
    );
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

    let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
    assert_eq!(run(&exact, &params), expected);
    assert_eq!(exact.usage(), usage);
    assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let request = CompilerRequest::new(request_profile(work, storage));
        let out = unframe(&run(&request, &params));
        assert!(reply(&out, 2)["error"].is_object());
        assert!(matches!(
            request.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    let out = unframe(&run(&cancelled, &params));
    assert_eq!(reply(&out, 2)["error"]["code"], -32800);
    assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

    let invalid = json!({
        "textDocument": { "uri": file },
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 0 },
        },
        "context": { "diagnostics": "invalid" },
    });
    let request = CompilerRequest::new(CompilerProfile::default());
    let out = unframe(&run(&request, &invalid));
    assert_eq!(reply(&out, 2)["error"]["code"], -32602);
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn a_fix_it_reaches_the_editor_as_a_code_action() {
    let path = scratch("lsp_fix.wzi", BROKEN);
    let document = json!({ "uri": to_uri(&path) });
    let out = talk(&script(&[
        &opened(&path, BROKEN),
        &[
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": [] },
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": [], "only": ["refactor"] },
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 0, "character": 0 },
                    },
                    "context": { "diagnostics": "not an array" },
                },
            }),
        ],
        &bye(),
    ]));
    let actions = reply(&out, 2)["result"]
        .as_array()
        .expect("actions")
        .clone();
    assert_eq!(actions.len(), 1, "{actions:?}");
    assert_eq!(actions[0]["kind"], json!("quickfix"));
    let edits = actions[0]["edit"]["changes"]
        .as_object()
        .expect("changes")
        .values()
        .next()
        .expect("edits")
        .as_array()
        .expect("a list")
        .clone();
    assert_eq!(edits[0]["newText"], json!(" uses io"));
    assert_eq!(reply(&out, 3)["result"], json!([]));
    assert_eq!(reply(&out, 4)["error"]["code"], -32602);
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
    let main_source = "import numbers as numbers\n\nfn require_int(n: Int) -> Int { n }\n\nfn main() {\n    let _ = require_int(numbers.value())\n}\n";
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
    let source = "import numbers as numbers\n\nfn main() {}\n";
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
fn a_bad_frame_is_an_error_not_a_disappearance() {
    let mut input = b"Content-Length: 3\r\n\r\nnot".to_vec();
    input.extend_from_slice(&frame(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {} })],
        &bye(),
    ])));
    let (out, ok) = talk_raw(&input);
    assert!(ok, "the server survived");
    assert_eq!(out[0]["error"]["code"], json!(-32700));
    // ...and the session kept going.
    assert!(out.iter().any(|m| m["id"] == json!(7)));
}

#[test]
fn invalid_json_rpc_envelopes_are_rejected_before_dispatch() {
    let out = talk(&script(&[
        &[
            json!([]),
            json!({ "jsonrpc": "1.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": true, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": null, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 1.5, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "initialize", "params": [] }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "initialize", "params": {} }),
        ],
        &bye(),
    ]));
    let errors: Vec<&Value> = out
        .iter()
        .filter(|message| message.get("error").is_some())
        .collect();
    assert_eq!(errors.len(), 7, "{errors:?}");
    assert_eq!(errors[0]["error"]["code"], -32600);
    assert_eq!(reply(&out, 1)["error"]["code"], -32600);
    assert_eq!(reply(&out, 2)["error"]["code"], -32600);
    assert_eq!(reply(&out, 3)["error"]["code"], -32602);
    assert!(reply(&out, 4)["result"].is_object());
}

#[test]
fn custom_positional_params_are_routable_and_notifications_stay_silent() {
    let out = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "custom/event", "params": [1] }),
            json!({ "jsonrpc": "2.0", "method": "custom/event", "params": true }),
            json!({ "jsonrpc": "2.0", "method": "textDocument/didClose", "params": [1] }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "custom/request", "params": [1] }),
            json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": [1] }),
            json!({ "jsonrpc": "2.0", "id": 4, "method": "custom/request", "params": true }),
        ],
        &bye(),
    ]));

    assert_eq!(reply(&out, 2)["error"]["code"], -32601);
    assert_eq!(reply(&out, 3)["error"]["code"], -32602);
    assert_eq!(reply(&out, 4)["error"]["code"], -32602);
    assert_eq!(
        out.iter()
            .filter(|message| message["method"] == "window/showMessage")
            .count(),
        1
    );
    assert!(!out.iter().any(|message| {
        message.get("error").is_some() && message.get("id").is_some_and(Value::is_null)
    }));
}

#[test]
fn request_ids_obey_the_lsp_integer_range() {
    let out = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": i32::MIN, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": i32::MAX, "method": "custom/request", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": i64::from(i32::MAX) + 1, "method": "custom/request", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": i64::from(i32::MIN) - 1, "method": "custom/request", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": "string-id", "method": "custom/request", "params": {} }),
        ],
        &bye(),
    ]));

    assert!(reply(&out, i64::from(i32::MIN))["result"].is_object());
    assert_eq!(reply(&out, i64::from(i32::MAX))["error"]["code"], -32601);
    assert_eq!(
        out.iter()
            .filter(|message| { message["id"].is_null() && message["error"]["code"] == -32600 })
            .count(),
        2
    );
    assert!(
        out.iter()
            .any(|message| { message["id"] == "string-id" && message["error"]["code"] == -32601 })
    );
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

#[test]
fn a_header_with_no_length_is_an_error_not_a_disappearance() {
    let mut input = b"X-Nonsense: 1\r\n\r\n".to_vec();
    input.extend_from_slice(&frame(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ])));
    let (out, ok) = talk_raw(&input);
    assert!(ok);
    assert_eq!(out[0]["error"]["code"], json!(-32700));
}

#[test]
fn conflicting_content_lengths_close_at_the_ambiguous_boundary() {
    let mut input = b"Content-Length: 2\r\nContent-Length: 99\r\n\r\n{}".to_vec();
    input.extend_from_slice(&frame(&[json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {},
    })]));
    let (out, ok) = talk_raw(&input);
    assert!(ok);
    assert_eq!(
        out.len(),
        1,
        "the ambiguous body was interpreted as another frame"
    );
    assert_eq!(out[0]["error"]["code"], json!(-32700));
    assert!(
        out[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("ambiguous")),
        "{}",
        out[0]
    );
}

#[test]
fn equal_duplicate_lengths_are_invalid_but_have_one_boundary() {
    let mut input = Cursor::new(
        b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
    );
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 64, 128),
        super::transport::Frame::Malformed(message) if message.contains("more than one")
    ));
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 64, 128),
        super::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn lsp_headers_and_explicit_content_types_are_validated_before_json() {
    for (header, expected) in [
        ("X-Non-Ascii: \u{e9}\r\n", "not ASCII"),
        (
            "Content-Type: application/vscode-jsonrpc; charset=utf-16\r\n",
            "charset must be UTF-8",
        ),
        (
            "Content-Type: application/vscode-jsonrpc; charset=\"utf-8\r\n",
            "invalid quoting",
        ),
        ("Content-Type: application/json\r\n", "vscode-jsonrpc"),
    ] {
        let bytes = format!("{header}Content-Length: 2\r\n\r\n{{}}Content-Length: 2\r\n\r\n{{}}");
        let mut input = Cursor::new(bytes.into_bytes());
        assert!(matches!(
            super::transport::read_message_with_limits(&mut input, 8, 256, 512),
            super::transport::Frame::Malformed(message) if message.contains(expected)
        ));
        assert!(matches!(
            super::transport::read_message_with_limits(&mut input, 8, 256, 512),
            super::transport::Frame::Message(message, _) if message == json!({})
        ));
    }

    for content_type in [
        "application/vscode-jsonrpc",
        "application/vscode-jsonrpc; charset=utf-8",
        "APPLICATION/VSCODE-JSONRPC; CHARSET=\"UTF8\"",
    ] {
        let bytes = format!("Content-Type: {content_type}\r\nContent-Length: 2\r\n\r\n{{}}");
        let mut input = Cursor::new(bytes.into_bytes());
        assert!(matches!(
            super::transport::read_message_with_limits(&mut input, 8, 256, 512),
            super::transport::Frame::Message(message, _) if message == json!({})
        ));
    }
}

#[test]
fn lsp_header_lines_require_crlf_without_losing_the_next_frame() {
    let mut input = Cursor::new(b"Content-Length: 2\n\n{}Content-Length: 2\r\n\r\n{}".to_vec());
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 256, 512),
        super::transport::Frame::Malformed(message) if message.contains("CRLF")
    ));
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 256, 512),
        super::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn a_declared_body_beyond_the_transport_ceiling_is_not_drained() {
    let prefix = format!(
        "Content-Length: {}\r\n\r\n",
        crate::wire::MAX_MESSAGE_BYTES as u64 + 1
    );
    let mut bytes = prefix.as_bytes().to_vec();
    bytes.extend_from_slice(b"body stays unread");
    let mut input = Cursor::new(bytes);
    assert!(matches!(
        super::transport::read_message_with_limits(
            &mut input,
            crate::wire::MAX_MESSAGE_BYTES,
            64,
            128,
        ),
        super::transport::Frame::Unrecoverable(message) if message.contains("transport limit")
    ));
    assert_eq!(input.position() as usize, prefix.len());
}

#[test]
fn a_malformed_frame_cannot_bypass_the_body_transport_ceiling() {
    let length = crate::wire::MAX_MESSAGE_BYTES as u64 + 1;
    for prefix in [
        format!("Content-Length: {length}\r\nBroken\r\n\r\n"),
        format!("Content-Length: {length}\r\nContent-Length: {length}\r\n\r\n"),
    ] {
        let mut bytes = prefix.as_bytes().to_vec();
        bytes.extend_from_slice(b"body stays unread");
        let mut input = Cursor::new(bytes);
        assert!(matches!(
            super::transport::read_message_with_limits(
                &mut input,
                crate::wire::MAX_MESSAGE_BYTES,
                64,
                256,
            ),
            super::transport::Frame::Unrecoverable(message) if message.contains("transport limit")
        ));
        assert_eq!(input.position() as usize, prefix.len());
    }
}

#[test]
fn an_oversized_body_is_discarded_before_the_next_frame() {
    let mut input =
        Cursor::new(b"Content-Length: 5\r\n\r\n12345Content-Length: 2\r\n\r\n{}".to_vec());
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 4, 32, 64),
        super::transport::Frame::Malformed(message) if message.contains("4-byte limit")
    ));
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 4, 32, 64),
        super::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn oversized_headers_are_drained_using_their_declared_body_length() {
    let mut input = Cursor::new(
        b"X: 1234567890\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
    );
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 32, 21),
        super::transport::Frame::Malformed(message) if message.contains("headers exceed")
    ));
    assert!(matches!(
        super::transport::read_message_with_limits(&mut input, 8, 32, 21),
        super::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn shutdown_closes_the_door_and_exit_needs_it() {
    let out = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "method": "exit", "params": {} })],
    ]));
    assert_eq!(reply(&out, 3)["error"]["code"], json!(-32600));

    // Exiting without a shutdown is a failure, as LSP requires.
    let (_, ok) = talk_raw(&frame(&[
        json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]));
    assert!(!ok);
}

#[test]
fn file_uris_convert_to_paths_strictly() {
    assert_eq!(
        super::identity::from_uri("file:///home/u/c.wzi").unwrap(),
        "/home/u/c.wzi"
    );
    assert_eq!(
        super::identity::to_uri("/home/u/c.wzi"),
        "file:///home/u/c.wzi"
    );
    assert_eq!(
        super::identity::from_uri("file://LOCALHOST/home/a%20b.wzi").unwrap(),
        "/home/a b.wzi"
    );
    assert_eq!(
        super::identity::from_uri("file://local%68ost/home/a%20b.wzi").unwrap(),
        "/home/a b.wzi"
    );
    assert_eq!(
        super::identity::to_uri(&super::identity::from_uri("untitled:Untitled%201").unwrap()),
        "untitled:Untitled%201"
    );
    assert_eq!(
        super::identity::to_uri(
            &super::identity::from_uri("vscode-notebook-cell:/Book/Cell%201").unwrap()
        ),
        "vscode-notebook-cell:/Book/Cell%201"
    );
    assert_eq!(
        super::identity::from_uri("FILE:///home/a%20b/c.wzi").unwrap(),
        "/home/a b/c.wzi"
    );
    assert_eq!(
        super::identity::from_uri("file:/home/u/c.wzi").unwrap(),
        "/home/u/c.wzi"
    );
    if cfg!(windows) {
        assert_eq!(
            super::identity::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
            "C:/a b/c.wzi"
        );
        assert_eq!(
            super::identity::to_uri("C:/a b/c.wzi"),
            "file:///C:/a%20b/c.wzi"
        );
        assert!(super::identity::from_uri("file:////server/share/a%20b.wzi").is_err());
        assert!(super::identity::from_uri("file:///C:/a%5Cb.wzi").is_err());
    } else {
        assert_eq!(
            super::identity::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
            "/C:/a b/c.wzi"
        );
        assert!(super::identity::from_uri("file://server/share/a%20b.wzi").is_err());
        assert_eq!(
            super::identity::to_uri(r"/tmp/a\b.wzi"),
            "file:///tmp/a%5Cb.wzi"
        );
    }
    for uri in [
        "file:///tmp/%",
        "file:///tmp/%XZ",
        "file:///tmp/%FF",
        "file:///tmp/a%2Fb.wzi",
        "file://bad%2Fhost/share.wzi",
        "file:///tmp/main.wzi?query",
        "file:///tmp/main.wzi#fragment",
        "file:///tmp\\main.wzi",
        "file:relative.wzi",
        "file://server/share.wzi",
        "file://ser%76er/share.wzi",
        "file://[::1]/share.wzi",
        "file://localhost:445/share.wzi",
    ] {
        assert!(super::identity::from_uri(uri).is_err(), "accepted {uri}");
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let remote = super::identity::from_uri_with_request(&request, "file://server/share/a.wzi");
    let error = crate::queries::publish_prepared_query(&request, remote).unwrap_err();
    assert!(error.to_string().contains("empty or localhost"));

    if cfg!(windows) {
        let request = CompilerRequest::new(CompilerProfile::default());
        let remote = super::identity::to_uri_with_request(&request, r"\\server\share\a.wzi");
        let error = crate::queries::publish_prepared_query(&request, remote).unwrap_err();
        assert!(error.to_string().contains("network or device path"));

        assert!(super::identity::root_path(&json!({ "rootPath": r"\\server\share" })).is_err());
        assert!(super::identity::root_path(&json!({ "rootPath": "//server/share" })).is_err());
        assert!(super::identity::root_path(&json!({ "rootPath": r"/\server\share" })).is_err());
        assert!(super::identity::root_path(&json!({ "rootPath": r"\/server/share" })).is_err());
        assert!(
            super::identity::root_path(&json!({ "rootPath": r"/\?\UNC\server\share" })).is_err()
        );
    }
}

#[test]
fn uri_and_document_owners_have_exact_and_abnormal_boundaries() {
    assert_owned_text_request_boundary(|request| {
        super::identity::percent_decode_with_request(request, "a%20b")
    });
    assert_owned_text_request_boundary(|request| {
        super::identity::percent_decode_path_with_request(request, "/a%20b/c.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        super::identity::percent_encode_with_request(request, "a b.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        super::identity::from_uri_with_request(request, "file:///a%20b.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        super::identity::to_uri_with_request(request, "a b.wzi")
    });

    let file = "untitled:owned-uri";
    let key = super::identity::version_key(file);
    let uris = HashMap::from([(key, file.to_string())]);
    assert_owned_text_request_boundary(|request| {
        super::identity::uri_for_with_request(request, file, &uris)
    });

    let document = json!({ "textDocument": { "uri": "file:///a%20b.wzi" } });
    assert_owned_text_request_boundary(|request| {
        super::identity::document_with_request(request, &document).map(|(_, path)| path)
    });
    let position = json!({
        "textDocument": { "uri": "file:///a%20b.wzi" },
        "position": { "line": 2, "character": 3 },
    });
    assert_owned_text_request_boundary(|request| {
        super::features::lsp_position(request, &position).map(|position| position.path)
    });

    for invalid in ["good%2", "good%XZ"] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = super::identity::percent_decode_with_request(&request, invalid).unwrap_err();
        assert!(matches!(&error, QueryError::Request(_)));
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let error =
        super::identity::percent_decode_path_with_request(&request, "/good/a%2Fb.wzi").unwrap_err();
    assert!(matches!(&error, QueryError::Request(_)));
    crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
    request.try_publish().unwrap();

    let invalid_position = json!({
        "textDocument": { "uri": "file:///a%20b.wzi" },
        "position": { "line": "two", "character": 3 },
    });
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = match super::features::lsp_position(&request, &invalid_position) {
        Ok(_) => panic!("an invalid LSP position must be rejected"),
        Err(error) => error,
    };
    assert!(matches!(&error, QueryError::Request(_)));
    crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
    request.try_publish().unwrap();
}

#[test]
fn a_file_document_keeps_the_clients_exact_uri_spelling() {
    let path = scratch("lsp_uri_spelling.wzi", BROKEN);
    let canonical = to_uri(&path);
    let uri = canonical.replacen("file:///", "FILE://LOCALHOST/", 1);
    assert_ne!(
        uri, canonical,
        "the fixture needs a noncanonical URI spelling"
    );
    let document = json!({ "uri": canonical });
    let out = talk(&script(&[
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": code_action_initialize_params(),
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "wizzy",
                        "version": 1,
                        "text": BROKEN,
                    },
                },
            }),
        ],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didChange",
            "params": {
                "textDocument": { "uri": canonical, "version": 2 },
                "contentChanges": [{ "text": BROKEN }],
            },
        })],
        &[json!({
            "jsonrpc": "2.0",
            "id": 2,
            "method": "textDocument/codeAction",
            "params": {
                "textDocument": document,
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": 0, "character": 0 },
                },
                "context": { "diagnostics": [] },
            },
        })],
        &[json!({
            "jsonrpc": "2.0",
            "method": "textDocument/didClose",
            "params": { "textDocument": { "uri": canonical } },
        })],
        &bye(),
    ]));
    let published: Vec<&Value> = out
        .iter()
        .filter(|message| message["method"] == "textDocument/publishDiagnostics")
        .collect();
    assert!(!published.is_empty());
    assert!(
        published
            .iter()
            .all(|message| message["params"]["uri"] == uri),
        "{published:?}"
    );
    let changes = reply(&out, 2)["result"][0]["edit"]["changes"]
        .as_object()
        .expect("code-action changes")
        .clone();
    assert!(changes.contains_key(&uri), "{changes:?}");
}

#[test]
fn malformed_document_uris_are_visible_and_never_opened() {
    let out = talk(&script(&[
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootUri": "file:///tmp/%ZZ" },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "initialize",
                "params": {},
            }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": "file:///tmp/%FF.wzi",
                        "languageId": "wizzy",
                        "version": 1,
                        "text": BROKEN,
                    },
                },
            }),
        ],
        &bye(),
    ]));
    let errors: Vec<&Value> = out
        .iter()
        .filter(|message| message["method"] == "window/showMessage")
        .collect();
    assert_eq!(reply(&out, 1)["error"]["code"], -32602);
    assert!(
        reply(&out, 1)["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("percent escape"))
    );
    assert!(reply(&out, 2)["result"].is_object());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors.iter().any(|message| {
        message["params"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("valid UTF-8"))
    }));
    assert!(
        !out.iter()
            .any(|message| message["method"] == "textDocument/publishDiagnostics")
    );
}

#[test]
fn malformed_positions_are_invalid_params_not_line_zero() {
    let path = scratch("lsp_bad_position.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&path) });
    let out = talk(&script(&[
        &opened(&path, PROGRAM),
        &[
            json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": { "textDocument": document },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 3,
                "method": "textDocument/definition",
                "params": {
                    "textDocument": document,
                    "position": { "line": 4_294_967_296_u64, "character": 0 },
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 4,
                "method": "textDocument/completion",
                "params": {
                    "textDocument": document,
                    "position": { "line": 0, "character": -1 },
                },
            }),
            json!({
                "jsonrpc": "2.0",
                "id": 5,
                "method": "textDocument/codeAction",
                "params": {
                    "textDocument": document,
                    "range": {
                        "start": { "line": 0, "character": 0 },
                        "end": { "line": 4_294_967_296_u64, "character": 0 },
                    },
                },
            }),
        ],
        &bye(),
    ]));
    for id in 2..=5 {
        assert_eq!(reply(&out, id)["error"]["code"], -32602, "request {id}");
    }
}

#[test]
fn a_virtual_document_keeps_its_uri_and_has_no_filename_diagnostic() {
    let uri = "untitled:Untitled%201";
    let out = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "wizzy",
                        "version": 1,
                        "text": BROKEN,
                    },
                },
            }),
        ],
        &bye(),
    ]));
    let publish = out
        .iter()
        .find(|message| {
            message["method"] == "textDocument/publishDiagnostics"
                && message["params"]["uri"] == uri
        })
        .expect("diagnostics for the virtual document");
    let diagnostics = publish["params"]["diagnostics"]
        .as_array()
        .expect("diagnostics");
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "missing-effect");
}

#[test]
fn initialize_accepts_a_workspace_folder_when_legacy_roots_are_absent() {
    let expected = if cfg!(windows) { "C:/a b" } else { "/C:/a b" };
    assert_eq!(
        super::identity::root_path(&json!({
            "rootUri": null,
            "rootPath": null,
            "workspaceFolders": [{ "uri": "file:///C:/a%20b", "name": "a b" }],
        })),
        Ok(Some(expected.to_string()))
    );
}

#[test]
fn hover_completion_and_definition_answer() {
    let path = scratch("lsp_queries.wzi", PROGRAM);
    let document = json!({ "uri": to_uri(&path) });
    let out = talk(&script(&[
        &opened(&path, PROGRAM),
        &[
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
                "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "textDocument/definition",
                "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 4, "method": "textDocument/completion",
                "params": { "textDocument": document, "position": { "line": 6, "character": 10 } },
            }),
        ],
        &bye(),
    ]));
    let hover = reply(&out, 2)["result"]["contents"]["value"]
        .as_str()
        .expect("hover text")
        .to_string();
    assert!(hover.contains("fn double"), "{hover}");
    assert!(hover.contains("fn(Int) -> Int"), "{hover}");
    assert_eq!(reply(&out, 3)["result"]["range"]["start"]["line"], json!(0));
    let items = reply(&out, 4)["result"]["items"]
        .as_array()
        .expect("items")
        .clone();
    assert!(items.iter().any(|item| item["label"] == json!("total")));
    assert!(items.iter().any(|item| item["label"] == json!("double")));
}

#[test]
fn completion_puts_what_would_fit_first() {
    // A cursor is a hole, so completion knows the type that belongs here
    // and offers what already has it before anything else, and the file
    // does not have to parse for that to work.
    const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";
    let path = scratch("lsp_fits.wzi", HALF);
    let out = talk(&script(&[
        &opened(&path, HALF),
        &[json!({
            "jsonrpc": "2.0", "id": 2, "method": "textDocument/completion",
            "params": {
                "textDocument": { "uri": to_uri(&path) },
                "position": { "line": 11, "character": 21 },
            },
        })],
        &bye(),
    ]));
    let items = reply(&out, 2)["result"]["items"]
        .as_array()
        .expect("items")
        .clone();
    let mut ranked: Vec<(&str, &str)> = items
        .iter()
        .map(|item| {
            (
                item["sortText"].as_str().unwrap_or(""),
                item["label"].as_str().unwrap_or(""),
            )
        })
        .collect();
    ranked.sort();
    let best: Vec<&str> = ranked.iter().take(2).map(|(_, name)| *name).collect();
    assert!(best.contains(&"n"), "{ranked:?}");
    assert!(
        !best.contains(&"s") && !best.contains(&"label"),
        "a String does not fit an Int: {ranked:?}"
    );
    assert!(
        items.iter().all(|item| item.get("preselect").is_none()),
        "a baseline client did not advertise preselect support: {items:?}"
    );
}

#[test]
fn an_unknown_method_is_an_error_not_a_hang() {
    let out = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/nonsense", "params": {} })],
        &bye(),
    ]));
    assert_eq!(reply(&out, 2)["error"]["code"], json!(-32601));
}

fn assert_callable_text(text: &str, inferred: bool, expanded: bool) {
    assert!(
        text.contains(if inferred {
            "Inferred authority: io"
        } else {
            "Inferred authority: none"
        }),
        "{text}"
    );
    assert!(
        text.contains(if expanded {
            "Declared ceiling: uses: audit, io"
        } else {
            "Declared ceiling: uses: io"
        }),
        "{text}"
    );
    assert!(
        text.contains(if expanded {
            "Reserved headroom: audit, io"
        } else if inferred {
            "Reserved headroom: none"
        } else {
            "Reserved headroom: io"
        }),
        "{text}"
    );
    assert!(
        text.contains(if inferred {
            "Behavior: state"
        } else {
            "Behavior: none"
        }),
        "{text}"
    );
    assert!(!text.contains("Callable facts incomplete"), "{text}");
    assert!(text.contains("where pending cancellation is also delivered"));
    assert!(text.contains("this summary does not bound synchronous host-callback duration"));
}

#[test]
fn callable_hover_and_completion_track_body_transitions_and_admission() {
    use crate::serve::tests::{CALLABLE_TARGETS, callable_cases, callable_position};
    let file = scratch("lsp-callables.wzi", CALLABLE_TARGETS);
    let uri = to_uri(&file);
    let mut messages = opened(&file, CALLABLE_TARGETS);
    let cases = callable_cases();
    for (index, (source, _, _)) in cases.iter().enumerate() {
        let (line, character) = callable_position(source, "answer()");
        messages.push(json!({ "jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": { "uri": uri, "version": index + 2 }, "contentChanges": [{ "text": source }]
        } }));
        messages.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 10, "method": "textDocument/hover", "params": {
            "textDocument": { "uri": uri }, "position": { "line": line, "character": character }
        } }));
        messages.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 11, "method": "textDocument/completion", "params": {
            "textDocument": { "uri": uri }, "position": { "line": line, "character": character }
        } }));
    }
    messages.extend(bye());
    let out = talk(&messages);
    for (index, (_, inferred, expanded)) in cases.iter().enumerate() {
        let hover = reply(&out, index as i64 * 2 + 10);
        assert_callable_text(
            hover["result"]["contents"]["value"].as_str().unwrap(),
            *inferred,
            *expanded,
        );
        let completion = reply(&out, index as i64 * 2 + 11);
        let answer = completion["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "answer")
            .unwrap();
        let text = answer["documentation"]["value"].as_str().unwrap();
        assert_callable_text(text, *inferred, *expanded);
        assert!(text.contains(if *expanded {
            "Required for admission: audit, io"
        } else {
            "Required for admission: io"
        }));
        let choose = completion["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["label"] == "choose")
            .unwrap();
        assert!(
            choose["documentation"]["value"]
                .as_str()
                .unwrap()
                .contains("Callable facts incomplete")
        );
    }
}

#[test]
fn callable_text_keeps_fuel_host_duration_and_unknown_bounds_distinct() {
    use crate::serve::tests::{CALLABLE_TARGETS, callable_position};
    let mut service = crate::queries::Service::new();
    let file = "untitled:callable-behavior";
    service
        .open_buffer(file, CALLABLE_TARGETS.to_string())
        .unwrap();
    let (line, character) = callable_position(CALLABLE_TARGETS, "spin()");
    let request = CompilerRequest::new(CompilerProfile::default());
    let position = LspPosition {
        path: file.to_string(),
        line,
        character,
    };
    let (session, offset) = selected_position(&request, &service, &position).unwrap();
    let hover = session
        .hover_with_request(&request, file, offset)
        .unwrap()
        .unwrap();
    let text = super::protocol::HoverText(&hover).to_string();
    assert!(hover.callable.as_ref().unwrap().inferred.is_empty());
    assert!(!hover.callable.as_ref().unwrap().unknown);
    assert!(text.contains("Behavior: none"));
    assert!(text.contains("where pending cancellation is also delivered"));
    hover.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();

    let source = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_stored.wzi"
    );
    service.open_buffer(file, source.to_string()).unwrap();
    for needle in ["read_text(\"/input\")", "stored()"] {
        let (line, character) = callable_position(source, needle);
        let request = CompilerRequest::new(CompilerProfile::default());
        let position = LspPosition {
            path: file.to_string(),
            line,
            character,
        };
        let (session, offset) = selected_position(&request, &service, &position).unwrap();
        let hover = session
            .hover_with_request(&request, file, offset)
            .unwrap()
            .unwrap();
        let facts = hover.callable.as_ref().unwrap();
        let text = super::protocol::HoverText(&hover).to_string();
        if needle.starts_with("read_text") {
            assert_eq!(facts.inferred, vec!["fs.read"]);
            assert_eq!(facts.behavior, vec!["nonportable", "state"]);
            assert!(!facts.unknown);
        } else {
            assert!(facts.unknown);
            assert!(text.contains("Callable facts incomplete"));
            assert!(text.contains("known lower bounds"));
        }
        assert!(text.contains("this summary does not bound synchronous host-callback duration"));
        hover.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }
}

#[test]
fn hover_shows_queue_waits_scope_waits_and_cancellation_delivery() {
    use crate::serve::tests::callable_position;
    let source = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/runtime_observations/static_suspension_twins.wzi"
    );
    let mut service = crate::queries::Service::new();
    let file = "untitled:suspension";
    service.open_buffer(file, source.to_string()).unwrap();
    for (needle, behavior) in [
        ("join()", vec!["suspend"]),
        ("send(3)", vec!["state", "suspend"]),
        ("receive()", vec!["state", "suspend"]),
        ("waits_for_children()}", vec!["suspend"]),
        ("hands_over()}", vec!["state", "suspend"]),
        ("pure_loop()}", vec![]),
    ] {
        let (line, character) = callable_position(source, needle);
        let request = CompilerRequest::new(CompilerProfile::default());
        let position = LspPosition {
            path: file.to_string(),
            line,
            character,
        };
        let (session, offset) = selected_position(&request, &service, &position).unwrap();
        let hover = session
            .hover_with_request(&request, file, offset)
            .unwrap()
            .unwrap();
        let facts = hover.callable.as_ref().expect(needle);
        assert_eq!(facts.behavior, behavior, "{needle}");
        assert!(!facts.unknown, "{needle}");
        let text = super::protocol::HoverText(&hover).to_string();
        assert!(
            text.contains(if behavior.is_empty() {
                "Behavior: none"
            } else if behavior.len() == 1 {
                "Behavior: suspend"
            } else {
                "Behavior: state, suspend"
            }),
            "{needle}: {text}"
        );
        assert!(text.contains("where pending cancellation is also delivered"));
        assert!(text.contains("loop back-edges can yield or deliver cancellation"));
        hover.retire_with_request(&request).unwrap();
        request.try_publish().unwrap();
    }
}

#[test]
fn callable_publication_limits_keep_hover_and_completion_atomic() {
    use crate::queries::QueryAnswer;
    use crate::serve::tests::{CALLABLE_TARGETS, callable_position};
    let file = "untitled:callable-publication";
    let (line, column) = callable_position(CALLABLE_TARGETS, "choose(\"body\")");
    let mut service = crate::queries::Service::new();
    service
        .open_buffer(file, CALLABLE_TARGETS.to_string())
        .unwrap();
    for completion in [false, true] {
        let mut run = |request: &CompilerRequest| {
            service.call_prepared_with_request(
                request,
                if completion { "symbols" } else { "hover" },
                &json!({ "file": file, "line": line, "column": column }),
                &[],
                |answer| {
                    match answer {
                        QueryAnswer::Hover(Some(hover)) => super::transport::prepare_reply(
                            request,
                            Some(&json!(7)),
                            &super::protocol::HoverReply {
                                contents: super::protocol::MarkupContent {
                                    kind: "markdown",
                                    value: super::protocol::HoverText(hover),
                                },
                            },
                        ),
                        QueryAnswer::Symbols(symbols) => {
                            let items = completion_items(
                                request,
                                symbols,
                                &[],
                                ClientCapabilities::default(),
                            )?;
                            super::transport::prepare_reply(
                                request,
                                Some(&json!(7)),
                                &super::protocol::CompletionReply {
                                    is_incomplete: false,
                                    items: &items,
                                    prefix_typability: None,
                                },
                            )
                        }
                        _ => panic!("requested a concrete callable projection"),
                    }
                    .map(|body| body.unwrap())
                },
            )
        };
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = run(&baseline).unwrap();
        assert!(expected.contains("Capture origins"));
        let exact = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: expected.len() as u64,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(run(&exact).unwrap(), expected);
        let one_under = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: expected.len() as u64 - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = run(&one_under).unwrap_err();
        assert!(matches!(
            error,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        let mut out = Vec::new();
        super::transport::publish_query_request_failed(&mut out, &one_under, Some(json!(7)), error)
            .unwrap();
        let replies = unframe(&out);
        assert_eq!(replies.len(), 1);
        assert!(replies[0].get("result").is_none());
        assert!(replies[0]["error"].is_object());
        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }
    assert_eq!(
        service.session_of(file).unwrap().source(file).unwrap(),
        Some(CALLABLE_TARGETS)
    );
}
