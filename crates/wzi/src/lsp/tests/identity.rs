use super::*;

use std::collections::HashMap;

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

use crate::lsp::identity::to_uri;
use crate::queries::QueryError;
use crate::serve::test_support::scratch;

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

#[test]
fn file_uris_convert_to_paths_strictly() {
    assert_eq!(
        crate::lsp::identity::from_uri("file:///home/u/c.wzi").unwrap(),
        "/home/u/c.wzi"
    );
    assert_eq!(
        crate::lsp::identity::to_uri("/home/u/c.wzi"),
        "file:///home/u/c.wzi"
    );
    assert_eq!(
        crate::lsp::identity::from_uri("file://LOCALHOST/home/a%20b.wzi").unwrap(),
        "/home/a b.wzi"
    );
    assert_eq!(
        crate::lsp::identity::from_uri("file://local%68ost/home/a%20b.wzi").unwrap(),
        "/home/a b.wzi"
    );
    assert_eq!(
        crate::lsp::identity::to_uri(
            &crate::lsp::identity::from_uri("untitled:Untitled%201").unwrap()
        ),
        "untitled:Untitled%201"
    );
    assert_eq!(
        crate::lsp::identity::to_uri(
            &crate::lsp::identity::from_uri("vscode-notebook-cell:/Book/Cell%201").unwrap()
        ),
        "vscode-notebook-cell:/Book/Cell%201"
    );
    assert_eq!(
        crate::lsp::identity::from_uri("FILE:///home/a%20b/c.wzi").unwrap(),
        "/home/a b/c.wzi"
    );
    assert_eq!(
        crate::lsp::identity::from_uri("file:/home/u/c.wzi").unwrap(),
        "/home/u/c.wzi"
    );
    if cfg!(windows) {
        assert_eq!(
            crate::lsp::identity::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
            "C:/a b/c.wzi"
        );
        assert_eq!(
            crate::lsp::identity::to_uri("C:/a b/c.wzi"),
            "file:///C:/a%20b/c.wzi"
        );
        assert!(crate::lsp::identity::from_uri("file:////server/share/a%20b.wzi").is_err());
        assert!(crate::lsp::identity::from_uri("file:///C:/a%5Cb.wzi").is_err());
    } else {
        assert_eq!(
            crate::lsp::identity::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
            "/C:/a b/c.wzi"
        );
        assert!(crate::lsp::identity::from_uri("file://server/share/a%20b.wzi").is_err());
        assert_eq!(
            crate::lsp::identity::to_uri(r"/tmp/a\b.wzi"),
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
        assert!(
            crate::lsp::identity::from_uri(uri).is_err(),
            "accepted {uri}"
        );
    }

    let request = CompilerRequest::new(CompilerProfile::default());
    let remote = crate::lsp::identity::from_uri_with_request(&request, "file://server/share/a.wzi");
    let error = crate::queries::publish_prepared_query(&request, remote).unwrap_err();
    assert!(error.to_string().contains("empty or localhost"));

    if cfg!(windows) {
        let request = CompilerRequest::new(CompilerProfile::default());
        let remote = crate::lsp::identity::to_uri_with_request(&request, r"\\server\share\a.wzi");
        let error = crate::queries::publish_prepared_query(&request, remote).unwrap_err();
        assert!(error.to_string().contains("network or device path"));

        assert!(
            crate::lsp::identity::root_path(&json!({ "rootPath": r"\\server\share" })).is_err()
        );
        assert!(crate::lsp::identity::root_path(&json!({ "rootPath": "//server/share" })).is_err());
        assert!(
            crate::lsp::identity::root_path(&json!({ "rootPath": r"/\server\share" })).is_err()
        );
        assert!(
            crate::lsp::identity::root_path(&json!({ "rootPath": r"\/server/share" })).is_err()
        );
        assert!(
            crate::lsp::identity::root_path(&json!({ "rootPath": r"/\?\UNC\server\share" }))
                .is_err()
        );
    }
}

#[test]
fn uri_and_document_owners_have_exact_and_abnormal_boundaries() {
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::percent_decode_with_request(request, "a%20b")
    });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::percent_decode_path_with_request(request, "/a%20b/c.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::percent_encode_with_request(request, "a b.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::from_uri_with_request(request, "file:///a%20b.wzi")
    });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::to_uri_with_request(request, "a b.wzi")
    });

    let file = "untitled:owned-uri";
    let key = crate::lsp::identity::version_key(file);
    let uris = HashMap::from([(key, file.to_string())]);
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::uri_for_with_request(request, file, &uris)
    });

    let document = json!({ "textDocument": { "uri": "file:///a%20b.wzi" } });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::identity::document_with_request(request, &document).map(|(_, path)| path)
    });
    let position = json!({
        "textDocument": { "uri": "file:///a%20b.wzi" },
        "position": { "line": 2, "character": 3 },
    });
    assert_owned_text_request_boundary(|request| {
        crate::lsp::features::lsp_position(request, &position).map(|position| position.path)
    });

    for invalid in ["good%2", "good%XZ"] {
        let request = CompilerRequest::new(CompilerProfile::default());
        let error =
            crate::lsp::identity::percent_decode_with_request(&request, invalid).unwrap_err();
        assert!(matches!(&error, QueryError::Request(_)));
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let error = crate::lsp::identity::percent_decode_path_with_request(&request, "/good/a%2Fb.wzi")
        .unwrap_err();
    assert!(matches!(&error, QueryError::Request(_)));
    crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
    request.try_publish().unwrap();

    let invalid_position = json!({
        "textDocument": { "uri": "file:///a%20b.wzi" },
        "position": { "line": "two", "character": 3 },
    });
    let request = CompilerRequest::new(CompilerProfile::default());
    let Err(error) = crate::lsp::features::lsp_position(&request, &invalid_position) else {
        panic!("an invalid LSP position must be rejected")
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
    let replies = talk(&script(&[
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
    let published: Vec<&Value> = replies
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
    let changes = reply(&replies, 2)["result"][0]["edit"]["changes"]
        .as_object()
        .expect("code-action changes")
        .clone();
    assert!(changes.contains_key(&uri), "{changes:?}");
}

#[test]
fn malformed_document_uris_are_visible_and_never_opened() {
    let replies = talk(&script(&[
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
    let errors: Vec<&Value> = replies
        .iter()
        .filter(|message| message["method"] == "window/showMessage")
        .collect();
    assert_eq!(reply(&replies, 1)["error"]["code"], -32602);
    assert!(
        reply(&replies, 1)["error"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("percent escape"))
    );
    assert!(reply(&replies, 2)["result"].is_object());
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(errors.iter().any(|message| {
        message["params"]["message"]
            .as_str()
            .is_some_and(|text| text.contains("valid UTF-8"))
    }));
    assert!(
        !replies
            .iter()
            .any(|message| message["method"] == "textDocument/publishDiagnostics")
    );
}

#[test]
fn a_virtual_document_keeps_its_uri_and_has_no_filename_diagnostic() {
    let uri = "untitled:Untitled%201";
    let replies = talk(&script(&[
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
    let publish = replies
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
