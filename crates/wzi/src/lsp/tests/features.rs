use super::*;

use std::collections::HashMap;
use std::fmt::Write as _;

use serde_json::{Value, json};
use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

use crate::lsp::documents::diagnostic_publications;
use crate::lsp::features::{
    LspPosition, completion_items, definition_location, selected_position, workspace_edit,
};
use crate::lsp::identity::to_uri;
use crate::lsp::protocol::ClientCapabilities;
use crate::queries::QueryError;
use crate::serve::test_support::{PROGRAM, scratch};

const COMPLETION_LINE: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn main() uses io {\n    let n = 3\n    let total: Int = \n    print(\"{total}{n}\")\n}\n";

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
        crate::lsp::features::fitting(request, service, &position)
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
        let Err(failure) = run(refusal_service, &request) else {
            panic!("a one-under fitting query must be refused")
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

fn completion_at(id: i64, path: &str, line: u32, character: u32) -> Value {
    json!({
        "jsonrpc": "2.0", "id": id, "method": "textDocument/completion",
        "params": {
            "textDocument": { "uri": to_uri(path) },
            "position": { "line": line, "character": character },
        },
    })
}

#[test]
fn typed_completion_reaches_answer_admission_and_zero_bytes_stays_sticky() {
    use crate::queries::{QueryAnswer, Service};
    use wizc::compiler_control::{CompilerLimits, CompilerRequest};

    let file = "untitled:large-completion";
    let mut source = String::from("fn main() -> Int {\n");
    for index in 0..128 {
        writeln!(source, "    let value{index} = {index}").unwrap();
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
                crate::lsp::transport::prepare_reply(
                    &request,
                    Some(&id),
                    &crate::lsp::protocol::CompletionReply {
                        incomplete: false,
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
    let models_source = include_str!(
        "../../../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi"
    );
    std::fs::write(&models, models_source).expect("models source");
    std::fs::write(
        &main,
        include_str!("../../../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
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
    let error = crate::lsp::features::contextualize_request_error(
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
    let serialized = serde_json::to_value(&edit).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(
        serialized["changes"][file][0]["newText"],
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
    assert_eq!(serde_json::to_value(&edit).unwrap(), serialized);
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
        include_str!(
            "../../../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi"
        ),
    )
    .expect("models source");
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!("../../../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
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
    let change =
        crate::lsp::features::rename_at(&request, &service, &params).expect("module rename");
    let mut output = Vec::new();
    crate::lsp::transport::publish_temporary_reply(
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
            crate::lsp::transport::prepare_reply(&request, id, &edit)
        },
    )
    .unwrap();
    let output = unframe(&output);
    assert_eq!(reply(&output, 2)["error"]["code"], -32803);
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    std::fs::remove_dir_all(root).expect("remove scratch project");
}

#[test]
fn positions_and_ranges_are_utf16() {
    // `tag` is at UTF-16 character 26, byte column 32: each astral emoji is two units, four bytes.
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
    let Err(error) = selected_position(&request, &service, &position) else {
        panic!("a position inside a UTF-16 surrogate pair must be rejected")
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
    let Err(error) = definition_location(
        &definition_request,
        &service,
        &uris,
        &wizc::api::Location {
            file: path.to_string(),
            span: wizc::span::Span::new(0, u32::MAX),
            start: wizc::span::At { line: 0, column: 0 },
            end: wizc::span::At { line: 0, column: 0 },
        },
    ) else {
        panic!("an invalid definition span must be rejected")
    };
    let QueryError::Compiler(error) = error else {
        panic!("an invalid compiler location must remain a compiler failure")
    };
    assert_eq!(error, CompilerError::Invalidated);
    assert_eq!(definition_request.try_publish(), Err(error));

    let diagnostic = |code, severity, end, message| FileDiagnostic {
        file: path.to_string(),
        start: wizc::span::At { line: 0, column: 0 },
        end: wizc::span::At { line: 0, column: 0 },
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
                    "completionItemKind": { "valueSet": [0, 21, 118_115] },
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
                        "completionItemKind": { "valueSet": [2_147_483_648_u64] },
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
                let output = run(&service, &warmup);
                assert!(reply(&unframe(&output), 7)["result"].is_object());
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
                let output = unframe(&bytes);
                assert_eq!(run(refusal_service, &request), bytes);
                assert!(reply(&output, 7)["error"].is_object());
                assert!(matches!(
                    request.try_publish(),
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }

            let cold_cancelled = (!warm).then(&make_service);
            let cancelled_service = cold_cancelled.as_ref().unwrap_or(&service);
            let cancelled = CompilerRequest::new(CompilerProfile::default());
            assert!(cancelled.cancel_handle().cancel());
            let output = unframe(&run(cancelled_service, &cancelled));
            assert_eq!(reply(&output, 7)["error"]["code"], -32800);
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
            let mut output = Vec::new();
            match found {
                Ok(Some(hover)) => crate::lsp::transport::publish_temporary_reply(
                    &mut output,
                    request,
                    Some(json!(7)),
                    hover,
                    |hover, id| {
                        crate::lsp::transport::prepare_reply(
                            request,
                            id,
                            &crate::lsp::protocol::HoverReply {
                                contents: crate::lsp::protocol::MarkupContent {
                                    kind: "markdown",
                                    value: crate::lsp::protocol::HoverText(hover),
                                },
                            },
                        )
                    },
                )
                .unwrap(),
                Ok(None) => {
                    crate::lsp::transport::publish_reply(&mut output, request, Some(json!(7)), ())
                        .unwrap();
                }
                Err(error) => crate::lsp::transport::publish_invalid_params(
                    &mut output,
                    request,
                    Some(json!(7)),
                    error,
                )
                .unwrap(),
            }
            output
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
            let mut output = Vec::new();
            match found {
                Ok(Some(location)) => crate::lsp::transport::publish_temporary_reply(
                    &mut output,
                    request,
                    Some(json!(7)),
                    location,
                    |location, id| {
                        let reply = definition_location(request, service, &uris, location)?;
                        crate::lsp::transport::prepare_reply(request, id, &reply)
                    },
                )
                .unwrap(),
                Ok(None) => {
                    crate::lsp::transport::publish_reply(&mut output, request, Some(json!(7)), ())
                        .unwrap();
                }
                Err(error) => crate::lsp::transport::publish_invalid_params(
                    &mut output,
                    request,
                    Some(json!(7)),
                    error,
                )
                .unwrap(),
            }
            output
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
                crate::lsp::features::fitting(request, completion_service, &completion_position)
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
                            Ok(symbols) => Ok(crate::lsp::features::CompletionOwners {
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
            let mut output = Vec::new();
            match owners {
                Ok(owners) => crate::lsp::transport::publish_temporary_reply(
                    &mut output,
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
                        crate::lsp::transport::prepare_reply(
                            request,
                            id,
                            &crate::lsp::protocol::CompletionReply {
                                incomplete: false,
                                items: &items,
                                prefix_typability: None,
                            },
                        )
                    },
                )
                .unwrap(),
                Err(error) => crate::lsp::transport::publish_request_failed(
                    &mut output,
                    request,
                    Some(json!(7)),
                    error,
                )
                .unwrap(),
            }
            output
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
    let mut output = Vec::new();
    crate::lsp::transport::publish_temporary_reply(
        &mut output,
        &request,
        Some(json!(7)),
        location,
        |location, id| {
            let empty = crate::queries::Service::new();
            let reply = definition_location(&request, &empty, &HashMap::new(), location)?;
            crate::lsp::transport::prepare_reply(&request, id, &reply)
        },
    )
    .unwrap();
    assert_eq!(reply(&unframe(&output), 7)["error"]["code"], -32803);
    assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
}

#[test]
fn code_action_owners_have_exact_and_abnormal_boundaries() {
    let file = "untitled:owned-code-action";
    let mut service = crate::queries::Service::new();
    service.open_buffer(file, BROKEN.to_string()).unwrap();
    let uris = HashMap::from([(crate::lsp::identity::version_key(file), file.to_string())]);
    let params = json!({
        "textDocument": { "uri": file },
        "range": {
            "start": { "line": 0, "character": 0 },
            "end": { "line": 0, "character": 0 },
        },
        "context": { "diagnostics": [] },
    });
    let run = |request: &CompilerRequest, params: &Value| {
        let mut output = Vec::new();
        match crate::lsp::features::code_actions(request, &service, &uris, params) {
            Ok(actions) => {
                crate::lsp::transport::publish_reply(
                    &mut output,
                    request,
                    Some(json!(2)),
                    &actions,
                )
                .unwrap();
            }
            Err(error) => crate::lsp::transport::publish_invalid_params(
                &mut output,
                request,
                Some(json!(2)),
                error,
            )
            .unwrap(),
        }
        output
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
        let output = unframe(&run(&request, &params));
        assert!(reply(&output, 2)["error"].is_object());
        assert!(matches!(
            request.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    assert!(cancelled.cancel_handle().cancel());
    let output = unframe(&run(&cancelled, &params));
    assert_eq!(reply(&output, 2)["error"]["code"], -32800);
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
    let output = unframe(&run(&request, &invalid));
    assert_eq!(reply(&output, 2)["error"]["code"], -32602);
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
    // The file does not have to parse for this to work.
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
    ranked.sort_unstable();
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
fn callable_hover_and_completion_track_body_transitions_and_admission() {
    use crate::serve::test_support::{CALLABLE_TARGETS, callable_cases, callable_position};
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
    use crate::serve::test_support::{CALLABLE_TARGETS, callable_position};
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
    let text = crate::lsp::protocol::HoverText(&hover).to_string();
    assert!(hover.callable.as_ref().unwrap().inferred.is_empty());
    assert!(!hover.callable.as_ref().unwrap().unknown);
    assert!(text.contains("Behavior: none"));
    assert!(text.contains("where pending cancellation is also delivered"));
    hover.retire_with_request(&request).unwrap();
    request.try_publish().unwrap();

    let source = include_str!(
        "../../../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_stored.wzi"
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
        let text = crate::lsp::protocol::HoverText(&hover).to_string();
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
    use crate::serve::test_support::callable_position;
    let source = include_str!(
        "../../../../wizc/tests/fixtures/embedded/programs/runtime_observations/static_suspension_twins.wzi"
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
        let text = crate::lsp::protocol::HoverText(&hover).to_string();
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
    use crate::serve::test_support::{CALLABLE_TARGETS, callable_position};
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
                        QueryAnswer::Hover(Some(hover)) => crate::lsp::transport::prepare_reply(
                            request,
                            Some(&json!(7)),
                            &crate::lsp::protocol::HoverReply {
                                contents: crate::lsp::protocol::MarkupContent {
                                    kind: "markdown",
                                    value: crate::lsp::protocol::HoverText(hover),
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
                            crate::lsp::transport::prepare_reply(
                                request,
                                Some(&json!(7)),
                                &crate::lsp::protocol::CompletionReply {
                                    incomplete: false,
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
        let mut output = Vec::new();
        crate::lsp::transport::publish_request_failed(
            &mut output,
            &one_under,
            Some(json!(7)),
            error,
        )
        .unwrap();
        let replies = unframe(&output);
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

#[test]
fn a_position_past_a_line_end_defaults_to_the_line_length() {
    let crlf = COMPLETION_LINE.replace('\n', "\r\n");
    let cr = COMPLETION_LINE.replace('\n', "\r");
    for (name, source) in [
        ("lsp_past_line_end.wzi", COMPLETION_LINE),
        ("lsp_past_line_end_crlf.wzi", crlf.as_str()),
        ("lsp_past_line_end_cr.wzi", cr.as_str()),
    ] {
        let path = scratch(name, source);
        let out = talk(&script(&[
            &opened(&path, source),
            &[
                completion_at(2, &path, 6, 21),
                completion_at(3, &path, 6, 999),
                completion_at(4, &path, 6, 22),
            ],
            &bye(),
        ]));
        let exact = reply(&out, 2);
        assert!(exact.get("error").is_none(), "{exact}");
        assert_eq!(exact["result"], reply(&out, 3)["result"], "{name}");
        assert_eq!(exact["result"], reply(&out, 4)["result"], "{name}");
    }
}

#[test]
fn a_position_past_an_unterminated_last_line_defaults_to_the_document_end() {
    let source = "fn main() {\n    let total = 1\n}";
    let path = scratch("lsp_past_document_end.wzi", source);
    let hover = |id: i64, character: u32| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "textDocument/hover",
            "params": {
                "textDocument": { "uri": to_uri(&path) },
                "position": { "line": 2, "character": character },
            },
        })
    };
    let out = talk(&script(&[
        &opened(&path, source),
        &[hover(2, 1), hover(3, 500)],
        &bye(),
    ]));
    assert!(reply(&out, 2).get("error").is_none());
    assert_eq!(reply(&out, 2)["result"], reply(&out, 3)["result"]);
}

#[test]
fn only_a_split_surrogate_pair_or_a_missing_line_refuses_a_position() {
    let source = "fn main() {\n    let s = \"\u{1F600}\"\n}\n";
    let path = scratch("lsp_surrogate_position.wzi", source);
    let out = talk(&script(&[
        &opened(&path, source),
        &[
            completion_at(2, &path, 1, 14),
            completion_at(3, &path, 99, 0),
        ],
        &bye(),
    ]));
    for id in [2, 3] {
        let refusal = reply(&out, id);
        assert_eq!(refusal["error"]["code"], -32602, "{refusal}");
        assert_eq!(
            refusal["error"]["message"],
            "position is outside the document or inside a UTF-16 surrogate pair"
        );
    }
}

#[test]
fn a_code_action_range_may_end_on_the_line_after_an_unterminated_last_line() {
    let source = "fn main() {\n}";
    let path = scratch("lsp_range_after_last_line.wzi", source);
    let action = |id: i64, end_line: u32, end_character: u32| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": to_uri(&path) },
                "range": {
                    "start": { "line": 0, "character": 0 },
                    "end": { "line": end_line, "character": end_character },
                },
                "context": { "diagnostics": [] },
            },
        })
    };
    let out = talk(&script(&[
        &opened(&path, source),
        &[
            action(2, 2, 0),
            action(3, 1, 999),
            action(4, 3, 0),
            action(5, 2, 1),
        ],
        &bye(),
    ]));
    assert_eq!(reply(&out, 2)["result"], json!([]));
    assert_eq!(reply(&out, 3)["result"], json!([]));
    for id in [4, 5] {
        assert_eq!(
            reply(&out, id)["error"]["message"],
            "range.end is outside the document or inside a UTF-16 surrogate pair"
        );
    }
}

#[test]
fn a_position_inside_a_crlf_terminator_is_the_line_end() {
    let source = "fn main() {\r\n\r\n}\r\n";
    let path = scratch("lsp_inside_crlf.wzi", source);
    let action = |id: i64, line: u32, start: u32, end: u32| {
        json!({
            "jsonrpc": "2.0", "id": id, "method": "textDocument/codeAction",
            "params": {
                "textDocument": { "uri": to_uri(&path) },
                "range": {
                    "start": { "line": line, "character": start },
                    "end": { "line": line, "character": end },
                },
                "context": { "diagnostics": [] },
            },
        })
    };
    let out = talk(&script(&[
        &opened(&path, source),
        &[action(2, 0, 12, 13), action(3, 1, 1, 2)],
        &bye(),
    ]));
    assert_eq!(reply(&out, 2)["result"], json!([]));
    assert_eq!(reply(&out, 3)["result"], json!([]));
}

#[test]
fn a_coordinate_past_the_lsp_uinteger_maximum_is_invalid_params() {
    let source = "fn main() {\n    let s = \"\u{e9}\"\n}\n";
    let path = scratch("lsp_uinteger_limit.wzi", source);
    let out = talk(&script(&[
        &opened(&path, source),
        &[
            completion_at(2, &path, 1, 2_147_483_647),
            completion_at(3, &path, 1, 2_147_483_648),
            completion_at(4, &path, 1, u32::MAX),
            completion_at(5, &path, 2_147_483_648, 0),
        ],
        &bye(),
    ]));
    assert!(reply(&out, 2).get("error").is_none(), "{}", reply(&out, 2));
    for (id, name) in [
        (3, "position.character"),
        (4, "position.character"),
        (5, "position.line"),
    ] {
        let refusal = reply(&out, id);
        assert_eq!(refusal["error"]["code"], -32602, "{refusal}");
        assert_eq!(
            refusal["error"]["message"],
            format!("{name} is past the LSP uinteger maximum of 2147483647")
        );
    }
}
