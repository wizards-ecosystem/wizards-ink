use super::*;

use std::io::Cursor;

use serde_json::{Value, json};

use crate::serve::test_support::{PROGRAM, scratch};

impl Workspaces {
    fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let answer = self
            .call_prepared_with_request(&request, name, arguments, |answer| Ok(answer.to_value()));
        crate::queries::publish_prepared_query(&request, answer)
    }

    fn call_prepared_with_handle_source<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        name: &str,
        arguments: &Value,
        fill_handle: impl FnMut(&mut [u8; 16]) -> Result<(), QueryError>,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        if name == "open" {
            self.open_with_handle_source(request, arguments, fill_handle, prepare)
        } else {
            self.call_prepared_with_request(request, name, arguments, prepare)
        }
    }
}

fn run(root: &Path, input: &mut dyn BufRead, replies: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), root, input, replies)
}

fn run_with_limit(
    workspaces: Workspaces,
    input: &mut dyn BufRead,
    replies: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    run_with_limits(
        CompilerProfile::default(),
        workspaces,
        input,
        replies,
        message_limit,
    )
}

fn talk(messages: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for message in messages {
        input.push_str(&message.to_string());
        input.push('\n');
    }
    let mut output = Vec::new();
    run(
        &std::env::temp_dir(),
        &mut Cursor::new(input.into_bytes()),
        &mut output,
    )
    .expect("the server runs");
    String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one object per line"))
        .collect()
}

fn initialize(id: u32, version: &str) -> Value {
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": "initialize",
        "params": {
            "protocolVersion": version,
            "capabilities": {},
            "clientInfo": { "name": "wzi-test", "version": "1" },
        },
    })
}

fn initialized() -> Value {
    json!({ "jsonrpc": "2.0", "method": "notifications/initialized" })
}

fn modern(id: u32, method: &str, mut params: Value) -> Value {
    params
        .as_object_mut()
        .expect("modern request parameters")
        .insert(
            "_meta".to_string(),
            json!({
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": {
                    "name": "wzi-modern-test",
                    "version": "1",
                },
            }),
        );
    json!({
        "jsonrpc": "2.0",
        "id": id,
        "method": method,
        "params": params,
    })
}

fn publication_cancel_failure(
    workspaces: &mut Workspaces,
    request: &CompilerRequest,
    arguments: &Value,
) -> QueryError {
    workspaces
        .call_prepared_with_handle_source(
            request,
            "open",
            arguments,
            |bytes| {
                *bytes = [0x5a; 16];
                Ok(())
            },
            |value| {
                assert!(request.cancel_handle().cancel());
                replies::prepare_modern_tool_response(request, &json!(7), &value)
            },
        )
        .expect_err("publication-time cancellation must refuse the open")
}

#[test]
fn legacy_answer_bytes_include_the_envelope_and_text_twin() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

    const EXPECTED: &str = r#"{"id":7,"jsonrpc":"2.0","result":{"content":[{"text":"{\n  \"result\": null\n}","type":"text"}],"isError":false,"structuredContent":{"result":null}}}"#;
    for bytes in [EXPECTED.len(), EXPECTED.len() - 1] {
        let limits = CompilerLimits {
            answer_bytes: bytes as u64,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let result = prepare_legacy_tool_response(&request, &json!(7), &Value::Null);
        if bytes == EXPECTED.len() {
            assert_eq!(result.unwrap(), EXPECTED);
            request.try_publish().unwrap();
        } else {
            let error = CompilerError::BudgetExceeded {
                accounting_version: 1,
                limits,
                field: wizc::compiler_control::LimitField::AnswerBytes,
            };
            assert_eq!(result, Err(QueryError::Compiler(error.clone())));
            assert_eq!(request.try_publish(), Err(error));
        }
    }
}

#[test]
fn a_zero_answer_limit_refuses_before_emitting_either_result_twin() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest, CompilerUsage};

    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let value = json!([1, 2, 3]);
    let failure = prepare_legacy_tool_response(&request, &json!(7), &value)
        .expect_err("a zero-byte answer limit must refuse the response");
    assert!(matches!(
        failure,
        QueryError::Compiler(CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(request.usage(), CompilerUsage::default());
    let QueryError::Compiler(error) = failure else {
        unreachable!()
    };
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn a_zero_answer_limit_refuses_a_borrowed_sarif_tool_result() {
    use std::cell::Cell;

    use crate::queries::{QueryAnswer, Service};
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

    const FILE: &str = "untitled:mcp-sarif-budget.wzi";
    let mut service = Service::new();
    service
        .open_buffer(FILE, "fn main() { missing }\n")
        .unwrap();
    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let received_sarif = Cell::new(false);
    let result = service.call_prepared_with_request(&request, "sarif", &json!({}), &[], |answer| {
        received_sarif.set(matches!(answer, QueryAnswer::Sarif(_)));
        prepare_legacy_tool_response(&request, &json!(7), answer)
    });
    let error = CompilerError::BudgetExceeded {
        accounting_version: 1,
        limits,
        field: wizc::compiler_control::LimitField::AnswerBytes,
    };
    assert!(received_sarif.get(), "SARIF stayed a serializable report");
    assert_eq!(result, Err(QueryError::Compiler(error.clone())));
    assert_eq!(request.try_publish(), Err(error));
}

#[test]
fn the_text_twin_keeps_the_existing_pretty_json_spelling() {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};

    let value = json!({ "light": "Ã©", "numbers": [1, 2] });
    let request = CompilerRequest::new(CompilerProfile::default());
    let body = prepare_legacy_tool_response(&request, &json!(7), &value).unwrap();
    let response: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(
        response["result"]["content"][0]["text"],
        serde_json::to_string_pretty(&value).unwrap()
    );
    assert_eq!(response["result"]["structuredContent"], value);
    request.try_publish().unwrap();
}

#[test]
fn the_pretty_json_adapter_carries_split_utf8_and_rejects_an_incomplete_tail() {
    use std::io::Write as _;

    let mut output = String::new();
    let mut writer = replies::Utf8FormatWriter::new(&mut output);
    writer.write_all(&[0xf0, 0x9f]).unwrap();
    writer.write_all(&[0x92]).unwrap();
    writer.write_all(&[0xa1]).unwrap();
    writer.finish().unwrap();
    assert_eq!(output, char::from_u32(0x1f4a1).unwrap().to_string());

    let mut output = String::new();
    let mut writer = replies::Utf8FormatWriter::new(&mut output);
    writer.write_all(&[0xc3]).unwrap();
    assert!(writer.finish().is_err());
    assert!(writer.flush().is_err());
    assert!(output.is_empty());
}

#[test]
fn modern_tool_answers_keep_the_previous_compact_wire_envelope() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

    let id = json!(7);
    let value = json!({ "light": "Ã©", "numbers": [1, 2] });
    let expected = replies::modern_payload(
        &id,
        json!({
            "content": [{
                "type": "text",
                "text": serde_json::to_string_pretty(&value).unwrap(),
            }],
            "structuredContent": value,
            "isError": false,
        }),
    )
    .unwrap()
    .to_string();
    for bytes in [expected.len(), expected.len() - 1] {
        let limits = CompilerLimits {
            answer_bytes: bytes as u64,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let prepared = replies::prepare_modern_tool_response(&request, &id, &value);
        if bytes == expected.len() {
            let body = prepared.unwrap();
            assert_eq!(body, expected);
            request.try_publish().unwrap();
        } else {
            let error = prepared.unwrap_err();
            let QueryError::Compiler(error) = error else {
                panic!("the one-under response must stop at the compiler boundary")
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.try_publish(), Err(error));
        }
    }
}

#[test]
fn workspace_handle_encoding_has_value_independent_accounting() {
    use wizc::compiler_control::{CompilerProfile, CompilerRequest};

    let patterns = [
        [0x00; 16],
        [0xff; 16],
        [
            0x00, 0x01, 0x0f, 0x10, 0x2a, 0x3b, 0x4c, 0x5d, 0x6e, 0x7f, 0x80, 0x91, 0xa2, 0xb3,
            0xc4, 0xd5,
        ],
    ];
    let mut expected_usage = None;
    for bytes in patterns {
        let request = CompilerRequest::new(CompilerProfile::default());
        let handle = encode_handle(&request, bytes).unwrap();
        assert_eq!(handle.len(), 35);
        assert_eq!(
            request.usage(),
            *expected_usage.get_or_insert_with(|| request.usage())
        );
        request.try_publish().unwrap();
    }
}

#[test]
fn colliding_workspace_handles_have_exact_request_boundaries() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

    let seeded = || {
        let mut workspaces =
            Workspaces::confined(&std::env::temp_dir()).expect("confined workspaces");
        workspaces.open.push(Workspace {
            handle: format!("ws_{}", "11".repeat(16)),
            service: crate::queries::Service::new(),
        });
        workspaces
    };
    let generate = |workspaces: &Workspaces, request: &CompilerRequest| {
        let mut candidates = [[0x11; 16], [0x22; 16]].into_iter();
        workspaces.fresh_handle(request, |bytes| {
            *bytes = candidates.next().expect("two handle candidates");
            Ok(())
        })
    };

    let baseline = seeded();
    let request = CompilerRequest::new(CompilerProfile::default());
    let handle = generate(&baseline, &request).unwrap();
    assert_eq!(handle, format!("ws_{}", "22".repeat(16)));
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(baseline.open.len(), 1);
    request.try_publish().unwrap();

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let exact = seeded();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    let handle = generate(&exact, &request).unwrap();
    assert_eq!(handle, format!("ws_{}", "22".repeat(16)));
    assert_eq!(request.usage(), usage);
    assert_eq!(exact.open.len(), 1);
    request.try_publish().unwrap();

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let workspaces = seeded();
        let capacity = workspaces.open.capacity();
        let expected_handle = workspaces.open[0].handle.clone();
        let request = CompilerRequest::new(profile(work, storage));
        let failure = generate(&workspaces, &request)
            .expect_err("a one-under request must reject the generated handle");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspaces.open.len(), 1);
        assert_eq!(workspaces.open[0].handle, expected_handle);
        assert_eq!(workspaces.open.capacity(), capacity);
        assert_eq!(
            workspaces
                .fresh_handle(&request, |_| panic!(
                    "a sticky request cannot ask for entropy"
                ))
                .expect_err("the failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            panic!("the one-under handle must stop at the compiler boundary")
        };
        assert_eq!(request.try_publish(), Err(error));
    }
}

#[test]
fn cancellation_after_a_handle_collision_preserves_the_workspace_registry() {
    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

    let mut workspaces = Workspaces::confined(&std::env::temp_dir()).expect("confined workspaces");
    workspaces.open.push(Workspace {
        handle: format!("ws_{}", "11".repeat(16)),
        service: crate::queries::Service::new(),
    });
    let capacity = workspaces.open.capacity();
    let expected_handle = workspaces.open[0].handle.clone();
    let request = CompilerRequest::new(CompilerProfile::default());
    let cancel = request.cancel_handle();
    let mut attempt = 0;
    let failure = workspaces
        .fresh_handle(&request, |bytes| {
            attempt += 1;
            if attempt == 1 {
                *bytes = [0x11; 16];
                Ok(())
            } else {
                assert!(cancel.cancel());
                request.poll().map_err(QueryError::from)
            }
        })
        .expect_err("cancellation must stop generation after the collision");
    assert_eq!(failure, QueryError::Compiler(CompilerError::Cancelled));
    assert_eq!(attempt, 2);
    assert_eq!(workspaces.open.len(), 1);
    assert_eq!(workspaces.open[0].handle, expected_handle);
    assert_eq!(workspaces.open.capacity(), capacity);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn refused_modern_responses_preserve_workspace_membership() {
    use wizc::compiler_control::{CompilerLimits, CompilerProfile, CompilerRequest};

    let file = scratch("modern_budget.wzi", "fn main() {}\n");
    let mut workspaces =
        Workspaces::confined(std::path::Path::new(&file).parent().unwrap()).unwrap();
    let capacity = workspaces.open.capacity();
    let limit = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    }
    .validate()
    .unwrap();
    let request = CompilerRequest::new(limit);
    let refused =
        workspaces.call_prepared_with_request(&request, "open", &json!({"file": file}), |value| {
            replies::prepare_modern_tool_response(&request, &json!(1), &value)
        });
    assert!(matches!(
        &refused,
        Err(QueryError::Compiler(
            wizc::compiler_control::CompilerError::BudgetExceeded { .. }
        ))
    ));
    assert!(workspaces.open.is_empty());
    assert_eq!(workspaces.open.capacity(), capacity);
    let QueryError::Compiler(error) = refused.unwrap_err() else {
        unreachable!()
    };
    assert_eq!(request.try_publish(), Err(error));

    let opened = workspaces.call("open", &json!({"file": file})).unwrap();
    let handle = opened["workspace"].clone();
    let request = CompilerRequest::new(limit);
    let failure = workspaces
        .call_prepared_with_request(
            &request,
            CLOSE_WORKSPACE,
            &json!({"workspace": handle}),
            |value| replies::prepare_modern_tool_response(&request, &json!(2), &value),
        )
        .expect_err("a zero-byte answer limit must refuse the close");
    assert!(matches!(
        failure,
        QueryError::Compiler(wizc::compiler_control::CompilerError::BudgetExceeded { .. })
    ));
    assert_eq!(workspaces.open.len(), 1);
    let QueryError::Compiler(error) = failure else {
        unreachable!()
    };
    assert_eq!(request.try_publish(), Err(error));

    let request = CompilerRequest::new(CompilerProfile::default());
    workspaces
        .call_prepared_with_request(
            &request,
            CLOSE_WORKSPACE,
            &json!({"workspace": handle}),
            |value| replies::prepare_modern_tool_response(&request, &json!(3), &value),
        )
        .unwrap();
    assert!(workspaces.open.is_empty());
    assert!(!request.cancel_handle().cancel());
}

#[test]
fn modern_workspace_open_has_exact_request_boundaries() {
    use wizc::compiler_control::{
        CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
    };

    let file = scratch("modern_open_boundary.wzi", "fn main() {}\n");
    let root = std::path::Path::new(&file).parent().unwrap();
    let arguments = json!({ "file": file });
    let run = |workspaces: &mut Workspaces, request: &CompilerRequest| {
        workspaces.call_prepared_with_handle_source(
            request,
            "open",
            &arguments,
            |bytes| {
                *bytes = [0x5a; 16];
                Ok(())
            },
            |value| replies::prepare_modern_tool_response(request, &json!(7), &value),
        )
    };

    let mut baseline = Workspaces::confined(root).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    let response: Value = serde_json::from_str(&run(&mut baseline, &request).unwrap()).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert_eq!(baseline.open.len(), 1);
    assert_eq!(
        response["result"]["structuredContent"]["workspace"]
            .as_str()
            .map(str::len),
        Some(35)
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
    let mut exact = Workspaces::confined(root).unwrap();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    run(&mut exact, &request).unwrap();
    assert_eq!(request.usage(), usage);
    assert_eq!(exact.open.len(), 1);

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let mut workspaces = Workspaces::confined(root).unwrap();
        let capacity = workspaces.open.capacity();
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&mut workspaces, &request).expect_err("open must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert!(workspaces.open.is_empty());
        assert_eq!(workspaces.open.capacity(), capacity);
        assert_eq!(
            run(&mut workspaces, &request).expect_err("failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let mut cancelled = Workspaces::confined(root).unwrap();
    let capacity = cancelled.open.capacity();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    assert!(request.cancel_handle().cancel());
    assert!(matches!(
        run(&mut cancelled, &request),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert!(cancelled.open.is_empty());
    assert_eq!(cancelled.open.capacity(), capacity);
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

    let mut cancelled = Workspaces::confined(root).unwrap();
    let capacity = cancelled.open.capacity();
    let request = CompilerRequest::new(CompilerProfile::default());
    let failure = publication_cancel_failure(&mut cancelled, &request, &arguments);
    assert!(matches!(
        failure,
        QueryError::Compiler(CompilerError::Cancelled)
    ));
    assert!(cancelled.open.is_empty());
    assert_eq!(cancelled.open.capacity(), capacity);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn modern_workspace_open_moves_existing_workspaces_at_an_exact_boundary() {
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

    let file = scratch("modern_nonempty_open_boundary.wzi", "fn main() {}\n");
    let root = std::path::Path::new(&file).parent().unwrap();
    let arguments = json!({ "file": file });
    let seeded = || {
        let mut workspaces = Workspaces::confined(root).unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        workspaces
            .call_prepared_with_handle_source(
                &request,
                "open",
                &arguments,
                |bytes| {
                    *bytes = [0x11; 16];
                    Ok(())
                },
                |value| replies::prepare_modern_tool_response(&request, &json!(6), &value),
            )
            .unwrap();
        assert_eq!(workspaces.open.len(), 1);
        workspaces
    };
    let run = |workspaces: &mut Workspaces, request: &CompilerRequest| {
        workspaces.call_prepared_with_handle_source(
            request,
            "open",
            &arguments,
            |bytes| {
                *bytes = [0x5a; 16];
                Ok(())
            },
            |value| replies::prepare_modern_tool_response(request, &json!(7), &value),
        )
    };

    let mut empty = Workspaces::confined(root).unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    run(&mut empty, &request).unwrap();
    let empty_usage = request.usage();

    let mut baseline = seeded();
    let existing_handle = baseline.open[0].handle.clone();
    let request = CompilerRequest::new(CompilerProfile::default());
    run(&mut baseline, &request).unwrap();
    let usage = request.usage();
    assert_eq!(usage.work, empty_usage.work + 38);
    assert_eq!(baseline.open.len(), 2);
    assert_eq!(baseline.open[0].handle, existing_handle);

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let mut exact = seeded();
    let existing_handle = exact.open[0].handle.clone();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    run(&mut exact, &request).unwrap();
    assert_eq!(request.usage(), usage);
    assert_eq!(exact.open.len(), 2);
    assert_eq!(exact.open[0].handle, existing_handle);

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let mut workspaces = seeded();
        let existing_handle = workspaces.open[0].handle.clone();
        let capacity = workspaces.open.capacity();
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&mut workspaces, &request).expect_err("open must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspaces.open.len(), 1);
        assert_eq!(workspaces.open[0].handle, existing_handle);
        assert_eq!(workspaces.open.capacity(), capacity);
        assert_eq!(
            run(&mut workspaces, &request).expect_err("failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let mut cancelled = seeded();
    let existing_handle = cancelled.open[0].handle.clone();
    let capacity = cancelled.open.capacity();
    let request = CompilerRequest::new(CompilerProfile::default());
    let failure = publication_cancel_failure(&mut cancelled, &request, &arguments);
    assert!(matches!(
        failure,
        QueryError::Compiler(CompilerError::Cancelled)
    ));
    assert_eq!(cancelled.open.len(), 1);
    assert_eq!(cancelled.open[0].handle, existing_handle);
    assert_eq!(cancelled.open.capacity(), capacity);
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn modern_workspace_close_has_exact_request_boundaries() {
    use wizc::compiler_control::{
        CompilerError, CompilerLimits, CompilerProfile, CompilerRequest, CompilerUsage,
    };

    let file = scratch("modern_close_boundary.wzi", "fn main() {}\n");
    let root = std::path::Path::new(&file).parent().unwrap();
    let opened = || {
        let mut workspaces = Workspaces::confined(root).unwrap();
        let answer = workspaces.call("open", &json!({ "file": file })).unwrap();
        let handle = answer["workspace"].as_str().unwrap().to_string();
        (workspaces, handle)
    };
    let run = |workspaces: &mut Workspaces, handle: &str, request: &CompilerRequest| {
        workspaces.call_prepared_with_request(
            request,
            CLOSE_WORKSPACE,
            &json!({ "workspace": handle }),
            |value| replies::prepare_modern_tool_response(request, &json!(7), &value),
        )
    };

    let (mut baseline, handle) = opened();
    let request = CompilerRequest::new(CompilerProfile::default());
    run(&mut baseline, &handle, &request).unwrap();
    let usage = request.usage();
    assert!(usage.work > 0);
    assert!(usage.storage > 0);
    assert!(baseline.open.is_empty());

    let profile = |work, storage| {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    };
    let (mut exact, handle) = opened();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    run(&mut exact, &handle, &request).unwrap();
    assert_eq!(request.usage(), usage);
    assert!(exact.open.is_empty());

    for (work, storage) in [
        (usage.work - 1, CompilerLimits::V1.storage),
        (CompilerLimits::V1.work, usage.storage - 1),
    ] {
        let (mut workspaces, handle) = opened();
        let request = CompilerRequest::new(profile(work, storage));
        let failure = run(&mut workspaces, &handle, &request).expect_err("close must be refused");
        assert!(matches!(
            failure,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(workspaces.open.len(), 1);
        assert_eq!(workspaces.open[0].handle, handle);
        assert_eq!(
            run(&mut workspaces, &handle, &request).expect_err("failure must be sticky"),
            failure
        );
        let QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
    }

    let (mut cancelled, handle) = opened();
    let request = CompilerRequest::new(profile(usage.work, usage.storage));
    assert!(request.cancel_handle().cancel());
    assert!(matches!(
        run(&mut cancelled, &handle, &request),
        Err(QueryError::Compiler(CompilerError::Cancelled))
    ));
    assert_eq!(cancelled.open.len(), 1);
    assert_eq!(cancelled.open[0].handle, handle);
    assert_eq!(request.usage(), CompilerUsage::default());
    assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
}

#[test]
fn the_tool_list_is_the_query_table() {
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    ]);
    assert_eq!(
        replies[0]["result"]["protocolVersion"],
        json!(LEGACY_PROTOCOL)
    );
    let instructions = replies[0]["result"]["instructions"]
        .as_str()
        .expect("server instructions");
    assert!(instructions.contains("project `root`"), "{instructions}");
    assert!(instructions.contains("semantic rename"), "{instructions}");
    let tools = replies[1]["result"]["tools"].as_array().expect("tools");
    assert_eq!(tools.len(), crate::queries::QUERIES.len());
    let open = tools
        .iter()
        .find(|tool| tool["name"] == json!("open"))
        .expect("open");
    assert_eq!(
        open["inputSchema"]["properties"]["file"]["type"],
        json!("string")
    );
    assert_eq!(
        open["inputSchema"]["allOf"][0]["oneOf"],
        json!([
            { "required": ["file"] },
            { "required": ["root"] },
        ])
    );
    let type_at = tools
        .iter()
        .find(|tool| tool["name"] == json!("typeAt"))
        .expect("typeAt");
    assert_eq!(
        type_at["inputSchema"]["properties"]["line"]["type"],
        json!("integer")
    );
    assert_eq!(
        type_at["inputSchema"]["required"],
        json!(["file", "line", "column"])
    );
}

#[test]
fn modern_discovery_and_tools_are_self_describing() {
    let file = scratch("modern-mcp.wzi", PROGRAM);
    let replies = talk(&[
        modern(1, "server/discover", json!({})),
        modern(2, "tools/list", json!({})),
        modern(3, "tools/list", json!({})),
        modern(4, "ping", json!({})),
        modern(
            5,
            "tools/call",
            json!({ "name": "open", "arguments": { "file": file } }),
        ),
        json!({
            "jsonrpc": "2.0", "id": 6, "method": "tools/list", "params": {},
        }),
        modern(7, "initialize", json!({})),
    ]);

    let discovery = &replies[0]["result"];
    assert_eq!(discovery["supportedVersions"], json!([MODERN_PROTOCOL]));
    assert_eq!(discovery["resultType"], json!("complete"));
    assert_eq!(discovery["cacheScope"], json!("public"));
    assert_eq!(discovery["ttlMs"], json!(TOOL_LIST_TTL_MS));
    assert_eq!(
        discovery["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
        json!("wzi")
    );

    let listing = &replies[1]["result"];
    assert_eq!(listing["resultType"], json!("complete"));
    assert_eq!(listing["cacheScope"], json!("public"));
    assert_eq!(listing["ttlMs"], json!(TOOL_LIST_TTL_MS));
    assert_eq!(listing["tools"], replies[2]["result"]["tools"]);
    let tools = listing["tools"].as_array().expect("modern tools");
    assert_eq!(tools.len(), crate::queries::QUERIES.len() + 1);
    let diagnostics = tools
        .iter()
        .find(|tool| tool["name"] == json!("diagnostics"))
        .expect("diagnostics");
    assert_eq!(diagnostics["inputSchema"]["required"], json!(["workspace"]));
    let explain = tools
        .iter()
        .find(|tool| tool["name"] == json!("explain"))
        .expect("explain");
    assert_eq!(explain["inputSchema"]["required"], json!(["code"]));
    let close = tools
        .iter()
        .find(|tool| tool["name"] == json!(CLOSE_WORKSPACE))
        .expect("closeWorkspace");
    assert_eq!(close["inputSchema"]["additionalProperties"], json!(false));

    assert_eq!(replies[3]["error"]["code"], json!(-32601));
    let opened = &replies[4]["result"];
    assert_eq!(opened["resultType"], json!("complete"));
    let handle = opened["structuredContent"]["workspace"]
        .as_str()
        .expect("workspace handle");
    assert!(handle.starts_with("ws_") && handle.len() == 35, "{handle}");
    assert!(
        opened["content"][0]["text"]
            .as_str()
            .expect("text twin")
            .contains(handle)
    );
    assert_eq!(replies[5]["error"]["code"], json!(-32602));
    assert_eq!(replies[6]["error"]["code"], json!(-32601));
}

#[test]
fn modern_metadata_is_an_executable_boundary() {
    let mut missing_capabilities = json!({
        "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL,
    });
    let missing_capabilities = json!({
        "jsonrpc": "2.0",
        "id": 2,
        "method": "tools/list",
        "params": { "_meta": missing_capabilities.take() },
    });
    let unsupported = json!({
        "jsonrpc": "2.0",
        "id": 3,
        "method": "server/discover",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": "1900-01-01",
                "io.modelcontextprotocol/clientCapabilities": {},
            },
        },
    });
    let malformed_client = json!({
        "jsonrpc": "2.0",
        "id": 4,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL,
                "io.modelcontextprotocol/clientCapabilities": {},
                "io.modelcontextprotocol/clientInfo": { "name": "missing-version" },
            },
        },
    });
    let malformed_key = json!({
        "jsonrpc": "2.0",
        "id": 5,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL,
                "io.modelcontextprotocol/clientCapabilities": {},
                "not a key": true,
            },
        },
    });
    let replies = talk(&[
        json!({
            "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {},
        }),
        missing_capabilities,
        unsupported,
        malformed_client,
        malformed_key,
    ]);
    assert_eq!(replies[0]["error"]["code"], json!(-32602));
    assert_eq!(replies[1]["error"]["code"], json!(-32602));
    assert_eq!(replies[2]["error"]["code"], json!(-32022));
    assert_eq!(
        replies[2]["error"]["data"],
        json!({
            "supported": [MODERN_PROTOCOL],
            "requested": "1900-01-01",
        })
    );
    assert_eq!(replies[3]["error"]["code"], json!(-32602));
    assert_eq!(replies[4]["error"]["code"], json!(-32602));
}

#[test]
fn modern_client_identity_is_optional() {
    let replies = talk(&[json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "tools/list",
        "params": {
            "_meta": {
                "io.modelcontextprotocol/protocolVersion": MODERN_PROTOCOL,
                "io.modelcontextprotocol/clientCapabilities": {},
            },
        },
    })]);

    assert_eq!(replies[0]["result"]["resultType"], json!("complete"));
    assert_eq!(
        replies[0]["result"]["tools"]
            .as_array()
            .expect("modern tools")
            .len(),
        crate::queries::QUERIES.len() + 1
    );
}

#[test]
fn modern_workspaces_are_explicit_isolated_and_releasable() {
    let first = scratch("modern_first.wzi", PROGRAM);
    let second = scratch("modern_second.wzi", "fn main() {\n    missing\n}\n");
    let mut workspaces = Workspaces::confined(&std::env::temp_dir()).unwrap();
    let first_open = workspaces
        .call("open", &json!({ "file": first }))
        .expect("first opens");
    let second_open = workspaces
        .call("open", &json!({ "file": second }))
        .expect("second opens");
    let first_handle = first_open["workspace"].as_str().expect("handle");
    let second_handle = second_open["workspace"].as_str().expect("handle");
    assert_ne!(first_handle, second_handle);

    let first_diagnostics = workspaces
        .call("diagnostics", &json!({ "workspace": first_handle }))
        .expect("first diagnostics");
    let second_diagnostics = workspaces
        .call("diagnostics", &json!({ "workspace": second_handle }))
        .expect("second diagnostics");
    assert_eq!(first_diagnostics, json!([]));
    assert!(
        !second_diagnostics
            .as_array()
            .expect("diagnostics")
            .is_empty()
    );
    assert!(
        workspaces
            .call("diagnostics", &json!({}))
            .expect_err("no implicit current workspace")
            .to_string()
            .contains("workspace")
    );

    assert_eq!(
        workspaces
            .call(CLOSE_WORKSPACE, &json!({ "workspace": first_handle }),)
            .expect("close"),
        json!({ "closed": true })
    );
    assert!(
        workspaces
            .call("diagnostics", &json!({ "workspace": first_handle }))
            .expect_err("closed handles stay closed")
            .to_string()
            .contains("closed workspace")
    );
    assert!(
        workspaces
            .call("diagnostics", &json!({ "workspace": second_handle }))
            .is_ok()
    );
}

#[test]
fn the_modern_workspace_registry_has_a_hard_capacity() {
    let mut workspaces = Workspaces::confined(&std::env::temp_dir()).unwrap();
    for index in 0..MAX_WORKSPACES {
        workspaces.open.push(Workspace {
            handle: format!("occupied-{index}"),
            service: crate::queries::Service::new(),
        });
    }
    let error = workspaces
        .call("open", &json!({ "file": "never-read.wzi" }))
        .expect_err("capacity is enforced before more state is created");
    assert!(
        error.to_string().contains(&MAX_WORKSPACES.to_string()),
        "{error}"
    );
    assert!(error.to_string().contains(CLOSE_WORKSPACE), "{error}");
}

#[test]
fn callable_queries_keep_both_mcp_twins_across_body_transitions() {
    use crate::serve::test_support::{
        CALLABLE_TARGETS, assert_callable_facts, callable_cases, callable_position,
    };
    let file = scratch("mcp-callables.wzi", CALLABLE_TARGETS);
    let cases = callable_cases();
    let mut requests = vec![
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "open", "arguments": { "file": file } } }),
    ];
    for (index, (source, _, _)) in cases.iter().enumerate() {
        let (line, column) = callable_position(source, "answer()");
        requests.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 3, "method": "tools/call", "params": { "name": "edit", "arguments": { "file": file, "source": source } } }));
        requests.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 4, "method": "tools/call", "params": { "name": "hover", "arguments": { "file": file, "line": line, "column": column } } }));
    }
    let replies = talk(&requests);
    let mut modern = Workspaces::confined(&std::env::temp_dir()).unwrap();
    let workspace = modern.call("open", &json!({ "file": file })).unwrap()["workspace"]
        .as_str()
        .unwrap()
        .to_string();
    for (index, (source, inferred, expanded)) in cases.iter().enumerate() {
        let legacy = &replies[index * 2 + 3]["result"];
        let twin: Value =
            serde_json::from_str(legacy["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(twin, legacy["structuredContent"]);
        assert_callable_facts(&twin["callable"], *inferred, *expanded);
        modern
            .call(
                "edit",
                &json!({ "workspace": workspace, "file": file, "source": source }),
            )
            .unwrap();
        let (line, column) = callable_position(source, "answer()");
        let request = wizc::compiler_control::CompilerRequest::new(
            wizc::compiler_control::CompilerProfile::default(),
        );
        let prepared = modern
            .call_prepared_with_request(
                &request,
                "hover",
                &json!({ "workspace": workspace, "file": file, "line": line, "column": column }),
                |answer| replies::prepare_modern_tool_response(&request, &json!(7), answer),
            )
            .unwrap();
        let reply: Value = serde_json::from_str(&prepared).unwrap();
        let modern = &reply["result"];
        assert_eq!(modern["resultType"], json!("complete"));
        let modern_twin: Value =
            serde_json::from_str(modern["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(modern_twin, modern["structuredContent"]);
        assert_eq!(modern_twin["callable"], twin["callable"]);
    }
}

#[test]
fn authority_transition_is_one_noncommitting_operation_in_both_mcp_eras() {
    let before = "pub fn answer() -> Int { 1 }\n";
    let file = scratch("mcp_authority_transition.wzi", before);
    let arguments = json!({"file":file,"source":"pub fn answer() -> Int { 2 }\n","expectedRevision":0,"beforeLine":0,"beforeColumn":7,"afterLine":0,"afterColumn":7});
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open","arguments":{"file":file}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"authorityTransition","arguments":arguments}}),
    ]);
    let legacy = &replies[2]["result"];
    let twin: Value = serde_json::from_str(legacy["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(twin, legacy["structuredContent"]);
    assert_eq!(twin["overall"], "noChange");
    let mut workspaces = Workspaces::confined(&std::env::temp_dir()).unwrap();
    let workspace = workspaces.call("open", &json!({"file":file})).unwrap()["workspace"]
        .as_str()
        .unwrap()
        .to_string();
    let mut arguments = arguments;
    arguments["workspace"] = json!(workspace);
    let request = wizc::compiler_control::CompilerRequest::new(
        wizc::compiler_control::CompilerProfile::default(),
    );
    let prepared = workspaces
        .call_prepared_with_request(&request, "authorityTransition", &arguments, |answer| {
            replies::prepare_modern_tool_response(&request, &json!(7), answer)
        })
        .unwrap();
    let modern: Value = serde_json::from_str(&prepared).unwrap();
    let modern_twin: Value =
        serde_json::from_str(modern["result"]["content"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(modern_twin, modern["result"]["structuredContent"]);
    assert_eq!(modern_twin, twin);
    assert_eq!(std::fs::read_to_string(file).unwrap(), before);
}

#[test]
fn authority_transition_distinguishes_growth_decrease_and_widening() {
    const BEFORE: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi"
    );
    const GROWTH: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi"
    );
    const CEILING: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi"
    );
    for (name, before, after, expected) in [
        (
            "mcp_growth.wzi",
            BEFORE,
            GROWTH,
            ["audit", "compatible", "increased", "unchanged"],
        ),
        (
            "mcp_decrease.wzi",
            GROWTH,
            BEFORE,
            ["changed", "compatible", "decreased", "unchanged"],
        ),
        (
            "mcp_widening.wzi",
            BEFORE,
            CEILING,
            ["changed", "clause-breaking{effect}", "unchanged", "widened"],
        ),
    ] {
        let file = scratch(name, before);
        let arguments = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":2,"beforeColumn":7,"afterLine":2,"afterColumn":7});
        let replies = talk(&[
            initialize(1, LEGACY_PROTOCOL),
            initialized(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open","arguments":{"file":file}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"authorityTransition","arguments":arguments}}),
        ]);
        let transition = &replies[2]["result"]["structuredContent"];
        assert_eq!(transition["assessed"], true, "{transition}");
        assert_eq!(
            [
                &transition["overall"],
                &transition["public_compatibility"],
                &transition["exercise"]["change"],
                &transition["ceiling"]["change"],
            ]
            .map(Value::clone),
            expected.map(|value| json!(value)),
            "{name}"
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }
}

#[test]
fn a_tool_call_answers_in_both_shapes() {
    let file = scratch("mcp.wzi", PROGRAM);
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "open", "arguments": { "file": file } },
        }),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": {
                "name": "allowedEffects",
                "arguments": { "file": file, "line": 6, "column": 10 },
            },
        }),
    ]);
    let answer = &replies[2]["result"];
    assert_eq!(answer["isError"], json!(false));
    assert_eq!(
        answer["structuredContent"]["allowed_effects"],
        json!(["io"])
    );
    assert!(
        answer["content"][0]["text"]
            .as_str()
            .expect("text")
            .contains("io")
    );
}

#[test]
fn an_unknown_tool_is_a_protocol_error() {
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "nonsense", "arguments": {} },
        }),
    ]);
    assert_eq!(replies[1]["error"]["code"], json!(-32602));
    assert!(replies[1].get("result").is_none());
}

#[test]
fn the_client_version_is_answered_when_it_is_one_we_speak() {
    let replies = talk(&[initialize(1, "2024-11-05")]);
    assert_eq!(replies[0]["result"]["protocolVersion"], json!("2024-11-05"));
    let replies = talk(&[initialize(1, "1999-01-01")]);
    assert_eq!(
        replies[0]["result"]["protocolVersion"],
        json!(LEGACY_PROTOCOL)
    );
    let replies = talk(&[initialize(1, MODERN_PROTOCOL)]);
    assert_eq!(
        replies[0]["result"]["protocolVersion"],
        json!(LEGACY_PROTOCOL),
        "the modern era is never negotiated through initialize"
    );
}

#[test]
fn envelopes_and_lifecycle_are_protocol_state() {
    let replies = talk(&[
        json!({ "id": 1, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "initialize",
            "params": { "protocolVersion": LEGACY_PROTOCOL },
        }),
        initialize(4, LEGACY_PROTOCOL),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" }),
        initialized(),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" }),
        initialize(7, LEGACY_PROTOCOL),
        json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }),
    ]);
    assert_eq!(replies[0]["error"]["code"], json!(-32600));
    assert_eq!(replies[1]["error"]["code"], json!(-32002));
    assert_eq!(replies[2]["error"]["code"], json!(-32602));
    assert_eq!(
        replies[3]["result"]["protocolVersion"],
        json!(LEGACY_PROTOCOL)
    );
    assert_eq!(replies[4]["error"]["code"], json!(-32002));
    assert!(replies[5]["result"]["tools"].is_array());
    assert_eq!(replies[6]["error"]["code"], json!(-32600));
    assert!(
        replies[6]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("exactly once")
    );
    assert_eq!(replies[7]["id"], json!(6));
    assert_eq!(replies[7]["result"], json!({}));
}

#[test]
fn completed_request_ids_are_not_retained_as_session_state() {
    let mut messages = vec![initialize(1, LEGACY_PROTOCOL), initialized()];
    messages.extend(
        (0..2_048).map(|_| json!({ "jsonrpc": "2.0", "id": 2, "method": "ping", "params": {} })),
    );
    let replies = talk(&messages);
    assert_eq!(replies.len(), 2_049);
    assert!(
        replies[1..]
            .iter()
            .all(|message| { message["id"] == json!(2) && message["result"] == json!({}) })
    );
}

#[test]
fn tool_protocol_errors_stay_outside_tool_results() {
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/list",
            "params": { "cursor": "never-issued" },
        }),
        json!({
            "jsonrpc": "2.0", "id": 3, "method": "tools/call",
            "params": { "name": "not-a-tool", "arguments": {} },
        }),
        json!({
            "jsonrpc": "2.0", "id": 4, "method": "tools/call",
            "params": { "name": "diagnostics", "task": {} },
        }),
        json!({ "jsonrpc": "2.0", "id": null, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "id": 5, "method": "ping" }),
        json!({ "jsonrpc": "2.0", "method": "notifications/unknown" }),
    ]);
    assert_eq!(replies.len(), 6, "notifications never receive a response");
    for response in &replies[1..4] {
        assert_eq!(response["error"]["code"], json!(-32602));
        assert!(response.get("result").is_none());
    }
    assert_eq!(replies[4]["error"]["code"], json!(-32600));
    assert!(replies[4].get("id").is_none());
    assert_eq!(replies[5]["id"], json!(5));
    assert!(replies[5]["result"].is_object());
}

#[test]
fn a_failure_answers_in_both_shapes_too() {
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({
            "jsonrpc": "2.0", "id": 2, "method": "tools/call",
            "params": { "name": "diagnostics", "arguments": {} },
        }),
    ]);
    let answer = &replies[1]["result"];
    assert_eq!(answer["isError"], json!(true));
    assert!(
        answer["structuredContent"]["error"].is_string(),
        "a program can parse the failure too: {answer}"
    );
}

#[test]
fn the_schema_says_what_the_query_accepts() {
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
    ]);
    let tools = replies[1]["result"]["tools"].as_array().expect("tools");
    for tool in tools {
        assert_eq!(
            tool["inputSchema"]["additionalProperties"],
            json!(false),
            "{}",
            tool["name"]
        );
    }
    let type_at = tools
        .iter()
        .find(|tool| tool["name"] == json!("typeAt"))
        .expect("typeAt");
    assert_eq!(
        type_at["inputSchema"]["properties"]["line"]["minimum"],
        json!(0)
    );
}

#[test]
fn a_line_that_is_not_json_is_answered_not_swallowed() {
    let mut input = String::from("not json\n");
    input.push_str(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }).to_string());
    input.push('\n');
    let mut output = Vec::new();
    run(
        &std::env::temp_dir(),
        &mut Cursor::new(input.into_bytes()),
        &mut output,
    )
    .expect("the server runs");
    let lines: Vec<Value> = String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(lines[0]["error"]["code"], json!(-32700));
    assert!(lines[0].get("id").is_none());
    assert_eq!(lines[1]["id"], json!(2));
}

#[test]
fn an_oversized_message_is_drained_before_the_next_line() {
    let mut input = "x".repeat(129);
    input.push('\n');
    input.push_str(&json!({ "jsonrpc": "2.0", "id": 2, "method": "ping" }).to_string());
    input.push('\n');
    let mut output = Vec::new();
    run_with_limit(
        Workspaces::confined(&std::env::temp_dir()).unwrap(),
        &mut Cursor::new(input.into_bytes()),
        &mut output,
        128,
    )
    .expect("the server runs");
    let lines: Vec<Value> = String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("json"))
        .collect();
    assert_eq!(lines[0]["error"]["code"], json!(-32700));
    assert!(lines[0].get("id").is_none());
    assert!(
        lines[0]["error"]["message"]
            .as_str()
            .unwrap()
            .contains("128-byte limit")
    );
    assert_eq!(lines[1]["id"], json!(2));
}

#[test]
fn legacy_structured_content_is_always_an_object_and_matches_its_twin() {
    let file = scratch("mcp_legacy_object.wzi", "fn main() {}\n");
    let replies = talk(&[
        initialize(1, LEGACY_PROTOCOL),
        initialized(),
        json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open","arguments":{"file":file}}}),
        json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"diagnostics","arguments":{}}}),
        json!({"jsonrpc":"2.0","id":4,"method":"tools/call","params":{"name":"hover","arguments":{"file":file,"line":0,"column":9}}}),
    ]);
    let structured = |index: usize| {
        let result = &replies[index]["result"];
        assert_eq!(result["isError"], false, "{result}");
        let twin: Value =
            serde_json::from_str(result["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(twin, result["structuredContent"]);
        result["structuredContent"].clone()
    };
    assert!(structured(1)["files"].is_array());
    assert_eq!(structured(2), json!({ "result": [] }));
    assert_eq!(structured(3), json!({ "result": null }));
}
