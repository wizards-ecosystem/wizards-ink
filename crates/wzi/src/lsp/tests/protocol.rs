use super::*;

use serde_json::json;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

use crate::lsp::identity::to_uri;
use crate::lsp::protocol::ClientCapabilities;
use crate::queries::QueryError;
use crate::serve::test_support::PROGRAM;

fn profile(work: u64, storage: u64, answer_bytes: u64) -> CompilerProfile {
    CompilerLimits {
        work,
        storage,
        answer_bytes,
        ..CompilerLimits::V1
    }
    .validate()
    .unwrap()
}

fn assert_one_under_refused<T: PartialEq + std::fmt::Debug>(
    usage: wizc::compiler_control::CompilerUsage,
    run: &impl Fn(&CompilerRequest, &mut crate::queries::Service) -> Result<T, QueryError>,
) {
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
}

#[test]
fn initialize_announces_what_the_server_can_do() {
    let replies = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ]));
    let capabilities = &replies[0]["result"]["capabilities"];
    assert_eq!(capabilities["hoverProvider"], json!(true));
    assert_eq!(capabilities["definitionProvider"], json!(true));
    assert_eq!(capabilities["renameProvider"], json!(true));
    assert_eq!(capabilities["documentFormattingProvider"], json!(true));
    assert_eq!(capabilities["codeActionProvider"], json!(false));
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
    let replies = talk(&script(&[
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
    assert_eq!(reply(&replies, 1)["error"]["code"], -32002);
    assert!(reply(&replies, 2)["result"].is_object());
    assert_eq!(reply(&replies, 3)["error"]["code"], -32600);
}

#[test]
fn initialize_refuses_a_position_encoding_the_server_cannot_honor() {
    let replies = talk(&[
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
    assert_eq!(reply(&replies, 1)["error"]["code"], -32602);
    assert!(reply(&replies, 2)["result"].is_object());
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
    let replies = talk(&script(&[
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
        publishes(&replies, "main.wzi").expect("workspace diagnostics")["params"]["diagnostics"]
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
fn initialize_projection_has_exact_request_boundaries() {
    use wizc::compiler_control::CompilerUsage;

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
                    "completionItemKind": { "valueSet": [1, 7, 21, 118_115] },
                },
            },
        },
    });
    let run = |request: &CompilerRequest, service: &mut crate::queries::Service| {
        let capabilities = ClientCapabilities::from_initialize_with_request(request, &params)?;
        let root = crate::lsp::identity::root_path_with_request(request, &params)?
            .expect("the fixture declares a root");
        let id = json!(7);
        let result = crate::lsp::protocol::initialize_result(capabilities);
        let (response, warning) =
            crate::lsp::prepare_initialize(request, service, Some(&root), Some(&id), &result)?;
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

    let mut service = crate::queries::Service::new();
    let exact = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
    assert_eq!(run(&exact, &mut service).unwrap(), expected);
    assert_eq!(exact.usage(), usage);
    assert_eq!(service.sessions().count(), 1);
    assert!(!exact.cancel_handle().cancel());
    assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

    assert_one_under_refused(usage, &run);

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
    use wizc::compiler_control::CompilerUsage;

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
        crate::lsp::prepare_initialize(request, service, Some(&root), Some(&id), &result)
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

    assert_one_under_refused(usage, &run);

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
    let Err(error) = wizc::api::Session::open_project_with_request(&terminal, &project) else {
        panic!("ordinary project loads must remain terminal")
    };
    assert!(matches!(error, CompilerError::Load(_)));
    assert_eq!(terminal.poll(), Err(error.clone()));
    assert_eq!(terminal.try_publish(), Err(error));

    std::fs::remove_dir_all(project).expect("remove scratch project");
}

#[test]
fn shutdown_closes_the_door_and_exit_needs_it() {
    let replies = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "method": "exit", "params": {} })],
    ]));
    assert_eq!(reply(&replies, 3)["error"]["code"], json!(-32600));

    let (_, ok) = talk_raw(&frame(&[
        json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
    ]));
    assert!(!ok);
}

#[test]
fn initialize_accepts_a_workspace_folder_when_legacy_roots_are_absent() {
    let expected = if cfg!(windows) { "C:/a b" } else { "/C:/a b" };
    assert_eq!(
        crate::lsp::identity::root_path(&json!({
            "rootUri": null,
            "rootPath": null,
            "workspaceFolders": [{ "uri": "file:///C:/a%20b", "name": "a b" }],
        })),
        Ok(Some(expected.to_string()))
    );
}

#[test]
fn a_failed_first_publication_leaves_the_session_usable() {
    let root =
        std::env::temp_dir().join(format!("wzi-lsp-failed-publication-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("project source directory");
    let entry = root.join("src/main.wzi");
    let broken = (0..300)
        .map(|index| format!("fn broken{index}() {{\n    print(\"hi\")\n}}\n"))
        .collect::<Vec<_>>()
        .concat();
    std::fs::write(&entry, broken).expect("broken project entry");
    let uri = to_uri(&entry.to_string_lossy());
    let initialize = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": { "rootPath": root.to_string_lossy() },
    });
    let mut first = Vec::new();
    crate::lsp::run(
        std::io::Cursor::new(frame(std::slice::from_ref(&initialize))),
        &mut first,
    )
    .expect("clean end of input");
    let header = find(&first, b"\r\n\r\n").expect("the initialize reply");
    let input = frame(&script(&[
        &[
            initialize,
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": uri,
                        "languageId": "wizzy",
                        "version": 1,
                        "text": "fn main() {}\n",
                    },
                },
            }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": uri },
                    "position": { "line": 0, "character": 0 },
                },
            }),
        ],
        &bye(),
    ]));
    let mut output = Vec::new();
    crate::lsp::run_with_profile(
        profile(
            CompilerLimits::V1.work,
            CompilerLimits::V1.storage,
            (first.len() - header - 4) as u64,
        ),
        std::io::Cursor::new(input),
        &mut output,
    )
    .expect("a clean shutdown");
    let replies = unframe(&output);
    assert!(
        replies.iter().any(|message| {
            message["method"] == json!("window/showMessage")
                && message["params"]["message"]
                    .as_str()
                    .is_some_and(|text| text.contains("diagnostics were not published"))
        }),
        "the failed publication is reported: {replies:?}"
    );
    assert_eq!(
        publishes(&replies, "main.wzi").expect("the opened document publishes")["params"]["diagnostics"],
        json!([])
    );
    assert!(reply(&replies, 2).get("error").is_none(), "{replies:?}");
    std::fs::remove_dir_all(root).expect("remove scratch project");
}
