use super::*;

use std::cell::Cell;
use std::io::Cursor;

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

use crate::lsp::transport::{Cancellations, write_request_failed};
use crate::queries::QueryError;

fn cancel_with(id: &Value) -> Value {
    json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": id } })
}

#[test]
fn reply_envelopes_have_an_exact_boundary_and_stop_before_the_result() {
    struct Counted<'cell>(&'cell Cell<u32>);
    impl serde::Serialize for Counted<'_> {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            self.0.set(self.0.get() + 1);
            serializer.serialize_str("unadmitted")
        }
    }
    use wizc::compiler_control::{CompilerLimits, CompilerRequest};

    #[derive(serde::Serialize)]
    struct AnswerPayload<'answer> {
        answer: &'answer str,
    }

    const EXPECTED: &str = r#"{"id":7,"jsonrpc":"2.0","result":{"answer":"Ã©"}}"#;
    let result = AnswerPayload { answer: "Ã©" };
    for bytes in [EXPECTED.len(), EXPECTED.len() - 1] {
        let limits = CompilerLimits {
            answer_bytes: bytes as u64,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let prepared = crate::lsp::transport::prepare_reply(&request, Some(&json!(7)), &result);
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

    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let visited = Cell::new(0);
    let id = json!(7);
    let result = Counted(&visited);
    let error = crate::queries::prepare_json(
        &request,
        &crate::lsp::transport::Reply {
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
fn a_cancellation_notification_is_accepted_without_a_reply() {
    let replies = talk(&script(&[
        &[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": 1234 } }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "$/cancelRequest", "params": { "id": 1234 } }),
        ],
        &bye(),
    ]));
    assert!(reply(&replies, 1)["result"].is_object());
    assert_eq!(reply(&replies, 2)["error"]["code"], -32600);
    assert!(reply(&replies, 99)["result"].is_null());
    assert!(replies.iter().all(|message| message["id"] != json!(1234)));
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
    cancellations.observe(&cancel_with(&json!("8")));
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
    cancellations.observe(&cancel_with(&json!(7)));
    let compiler = CompilerRequest::new(CompilerProfile::default());
    assert!(queued.begin(compiler.cancel_handle()).is_err());
    assert_eq!(compiler.poll(), Ok(()));

    cancellations.observe(&request(8));
    drop(cancellations.queued(&json!(8)));
    cancellations.observe(&cancel_with(&json!(8)));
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
                cancellations.observe(&cancel_with(&json!(round)));
            })
        };
        drop(in_flight);

        let next = CompilerRequest::new(CompilerProfile::default());
        let _in_flight = cancellations.begin(&json!(round + 1), next.cancel_handle());
        racing.join().expect("the reader thread");

        assert_eq!(next.poll(), Ok(()));
    }
}

#[test]
fn a_cancellation_after_retirement_reaches_nothing_and_a_stale_handle_reaches_nothing_new() {
    let cancellations = Cancellations::default();

    let first = CompilerRequest::new(CompilerProfile::default());
    let stale = first.cancel_handle();
    let in_flight = cancellations.begin(&json!(1), first.cancel_handle());
    cancellations.observe(&cancel_with(&json!(1)));
    assert_eq!(first.poll(), Err(CompilerError::Cancelled));
    drop(in_flight);

    let second = CompilerRequest::new(CompilerProfile::default());
    cancellations.observe(&cancel_with(&json!(2)));
    let in_flight = cancellations.begin(&json!(2), second.cancel_handle());
    assert_eq!(
        second.poll(),
        Ok(()),
        "a cancel before the request began reaches nothing"
    );
    drop(in_flight);
    cancellations.observe(&cancel_with(&json!(2)));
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
    cancellations.observe(&cancel_with(&json!(1)));
    assert_eq!(third.poll(), Err(CompilerError::Cancelled));
}

#[test]
fn a_cancelled_answer_carries_the_request_cancelled_code() {
    let mut output = Vec::new();
    write_request_failed(
        &mut output,
        Some(json!(4)),
        &QueryError::Compiler(CompilerError::Cancelled),
    )
    .unwrap();
    write_request_failed(
        &mut output,
        Some(json!(5)),
        &QueryError::Request("no such position".into()),
    )
    .unwrap();
    let output = unframe(&output);
    assert_eq!(reply(&output, 4)["error"]["code"], -32800);
    assert_eq!(
        reply(&output, 4)["error"]["data"]["code"],
        json!("compiler-cancelled")
    );
    assert_eq!(reply(&output, 5)["error"]["code"], -32803);
}

#[test]
fn no_id_query_failures_retire_active_messages_and_preserve_sticky_stops() {
    let mut output = Vec::new();
    let active = CompilerRequest::new(CompilerProfile::default());
    let failure = crate::lsp::request_error(&active, format_args!("invalid notification"));
    let construction = active.usage();
    crate::lsp::transport::publish_invalid_params(&mut output, &active, None, failure).unwrap();
    assert!(output.is_empty());
    assert_eq!(active.usage().work, construction.work + 1);
    assert_eq!(active.try_publish(), Err(CompilerError::Invalidated));

    let sticky = CompilerRequest::new(CompilerProfile::default());
    let error = sticky.fail(CompilerError::Cancelled);
    crate::lsp::transport::publish_invalid_params(
        &mut output,
        &sticky,
        None,
        QueryError::Compiler(error.clone()),
    )
    .unwrap();
    assert!(output.is_empty());
    assert_eq!(sticky.try_publish(), Err(error));
}

#[test]
fn notification_failures_retire_owned_errors_and_preserve_sticky_stops() {
    let mut output = Vec::new();
    let active = CompilerRequest::new(CompilerProfile::default());
    let failure = crate::lsp::request_error(&active, format_args!("invalid notification"));
    crate::lsp::transport::publish_notification_failure(
        &mut output,
        &active,
        "document was not changed",
        failure,
    )
    .unwrap();
    let messages = unframe(&output);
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
    crate::lsp::transport::publish_notification_failure(
        &mut Vec::new(),
        &load,
        "document reload failed",
        failure,
    )
    .unwrap();
    assert_eq!(load.try_publish(), Err(CompilerError::Invalidated));

    let cancelled = CompilerRequest::new(CompilerProfile::default());
    let failure = crate::lsp::request_error(&cancelled, format_args!("invalid notification"));
    assert!(cancelled.cancel_handle().cancel());
    crate::lsp::transport::publish_notification_failure(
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
    let failure = crate::lsp::request_error(&refused, format_args!("invalid notification"));
    crate::lsp::transport::publish_notification_failure(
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
    let mut output = Vec::new();
    let request = CompilerRequest::new(CompilerProfile::default());
    crate::lsp::transport::publish_failure(
        &mut output,
        &request,
        Some(json!(4)),
        &QueryError::Compiler(CompilerError::Cancelled),
    )
    .unwrap();
    let request = CompilerRequest::new(CompilerProfile::default());
    crate::lsp::transport::publish_failure(
        &mut output,
        &request,
        Some(json!(5)),
        "no such position",
    )
    .unwrap();

    let output = unframe(&output);
    assert_eq!(reply(&output, 4)["error"]["code"], -32800);
    assert_eq!(
        reply(&output, 4)["error"]["data"]["code"],
        "compiler-cancelled"
    );
    assert_eq!(
        reply(&output, 4)["error"]["message"],
        "compiler operation cancelled"
    );
    assert_eq!(reply(&output, 5)["error"]["code"], -32803);
    assert!(reply(&output, 5)["error"].get("data").is_none());
    assert_eq!(reply(&output, 5)["error"]["message"], "no such position");
}

#[test]
fn a_bad_frame_is_an_error_not_a_disappearance() {
    let mut input = b"Content-Length: 3\r\n\r\nnot".to_vec();
    input.extend_from_slice(&frame(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {} })],
        &bye(),
    ])));
    let (replies, ok) = talk_raw(&input);
    assert!(ok, "the server survived");
    assert_eq!(replies[0]["error"]["code"], json!(-32700));
    assert!(replies.iter().any(|message| message["id"] == json!(7)));
}

#[test]
fn invalid_json_rpc_envelopes_are_rejected_before_dispatch() {
    let replies = talk(&script(&[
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
    let errors: Vec<&Value> = replies
        .iter()
        .filter(|message| message.get("error").is_some())
        .collect();
    assert_eq!(errors.len(), 7, "{errors:?}");
    assert_eq!(errors[0]["error"]["code"], -32600);
    assert_eq!(reply(&replies, 1)["error"]["code"], -32600);
    assert_eq!(reply(&replies, 2)["error"]["code"], -32600);
    assert_eq!(reply(&replies, 3)["error"]["code"], -32602);
    assert!(reply(&replies, 4)["result"].is_object());
}

#[test]
fn custom_positional_params_are_routable_and_notifications_stay_silent() {
    let replies = talk(&script(&[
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

    assert_eq!(reply(&replies, 2)["error"]["code"], -32601);
    assert_eq!(reply(&replies, 3)["error"]["code"], -32602);
    assert_eq!(reply(&replies, 4)["error"]["code"], -32602);
    assert_eq!(
        replies
            .iter()
            .filter(|message| message["method"] == "window/showMessage")
            .count(),
        1
    );
    assert!(!replies.iter().any(|message| {
        message.get("error").is_some() && message.get("id").is_some_and(Value::is_null)
    }));
}

#[test]
fn request_ids_obey_the_lsp_integer_range() {
    let replies = talk(&script(&[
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

    assert!(reply(&replies, i64::from(i32::MIN))["result"].is_object());
    assert_eq!(
        reply(&replies, i64::from(i32::MAX))["error"]["code"],
        -32601
    );
    assert_eq!(
        replies
            .iter()
            .filter(|message| { message["id"].is_null() && message["error"]["code"] == -32600 })
            .count(),
        2
    );
    assert!(
        replies
            .iter()
            .any(|message| { message["id"] == "string-id" && message["error"]["code"] == -32601 })
    );
}

#[test]
fn a_header_with_no_length_is_an_error_not_a_disappearance() {
    let mut input = b"X-Nonsense: 1\r\n\r\n".to_vec();
    input.extend_from_slice(&frame(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &bye(),
    ])));
    let (replies, ok) = talk_raw(&input);
    assert!(!ok, "a frame with no length cannot be drained");
    assert_eq!(replies[0]["error"]["code"], json!(-32700));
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
    let (replies, ok) = talk_raw(&input);
    assert!(!ok, "a fatal transport failure is not a clean exit");
    assert_eq!(
        replies.len(),
        1,
        "the ambiguous body was interpreted as another frame"
    );
    assert_eq!(replies[0]["error"]["code"], json!(-32700));
    assert!(
        replies[0]["error"]["message"]
            .as_str()
            .is_some_and(|message| message.contains("ambiguous")),
        "{}",
        replies[0]
    );
}

#[test]
fn equal_duplicate_lengths_are_invalid_but_have_one_boundary() {
    let mut input = Cursor::new(
        b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
    );
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 64, 128),
        crate::lsp::transport::Frame::Malformed(message) if message.contains("more than one")
    ));
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 64, 128),
        crate::lsp::transport::Frame::Message(message, _) if message == json!({})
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
            crate::lsp::transport::read_message_with_limits(&mut input, 8, 256, 512),
            crate::lsp::transport::Frame::Malformed(message) if message.contains(expected)
        ));
        assert!(matches!(
            crate::lsp::transport::read_message_with_limits(&mut input, 8, 256, 512),
            crate::lsp::transport::Frame::Message(message, _) if message == json!({})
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
            crate::lsp::transport::read_message_with_limits(&mut input, 8, 256, 512),
            crate::lsp::transport::Frame::Message(message, _) if message == json!({})
        ));
    }
}

#[test]
fn lsp_header_lines_require_crlf_without_losing_the_next_frame() {
    let mut input = Cursor::new(b"Content-Length: 2\n\n{}Content-Length: 2\r\n\r\n{}".to_vec());
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 256, 512),
        crate::lsp::transport::Frame::Malformed(message) if message.contains("CRLF")
    ));
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 256, 512),
        crate::lsp::transport::Frame::Message(message, _) if message == json!({})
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
        crate::lsp::transport::read_message_with_limits(
            &mut input,
            crate::wire::MAX_MESSAGE_BYTES,
            64,
            128,
        ),
        crate::lsp::transport::Frame::Unrecoverable(message) if message.contains("transport limit")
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
            crate::lsp::transport::read_message_with_limits(
                &mut input,
                crate::wire::MAX_MESSAGE_BYTES,
                64,
                256,
            ),
            crate::lsp::transport::Frame::Unrecoverable(message) if message.contains("transport limit")
        ));
        assert_eq!(input.position() as usize, prefix.len());
    }
}

#[test]
fn an_oversized_body_is_discarded_before_the_next_frame() {
    let mut input =
        Cursor::new(b"Content-Length: 5\r\n\r\n12345Content-Length: 2\r\n\r\n{}".to_vec());
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 4, 32, 64),
        crate::lsp::transport::Frame::Malformed(message) if message.contains("4-byte limit")
    ));
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 4, 32, 64),
        crate::lsp::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn oversized_headers_are_drained_using_their_declared_body_length() {
    let mut input = Cursor::new(
        b"X: 1234567890\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
    );
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 32, 21),
        crate::lsp::transport::Frame::Malformed(message) if message.contains("headers exceed")
    ));
    assert!(matches!(
        crate::lsp::transport::read_message_with_limits(&mut input, 8, 32, 21),
        crate::lsp::transport::Frame::Message(message, _) if message == json!({})
    ));
}

#[test]
fn an_unknown_method_is_an_error_not_a_hang() {
    let replies = talk(&script(&[
        &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
        &[json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/nonsense", "params": {} })],
        &bye(),
    ]));
    assert_eq!(reply(&replies, 2)["error"]["code"], json!(-32601));
}

#[test]
fn a_request_backlog_overload_is_not_a_clean_exit() {
    struct TrackedInput {
        input: Cursor<Vec<u8>>,
        _reading: std::sync::mpsc::Sender<()>,
    }
    impl std::io::Read for TrackedInput {
        fn read(&mut self, buffer: &mut [u8]) -> std::io::Result<usize> {
            self.input.read(buffer)
        }
    }
    impl std::io::BufRead for TrackedInput {
        fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
            self.input.fill_buf()
        }
        fn consume(&mut self, amount: usize) {
            self.input.consume(amount);
        }
    }
    struct OutputAfterReading {
        reading: std::sync::mpsc::Receiver<()>,
        written: Vec<u8>,
    }
    impl std::io::Write for OutputAfterReading {
        fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
            let _ = self.reading.recv();
            self.written.extend_from_slice(bytes);
            Ok(bytes.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    let messages: Vec<Value> = (0..200)
        .map(|id| json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown", "params": {} }))
        .collect();
    let (sender, reading) = std::sync::mpsc::channel();
    let mut output = OutputAfterReading {
        reading,
        written: Vec::new(),
    };
    let result = crate::lsp::run(
        TrackedInput {
            input: Cursor::new(frame(&messages)),
            _reading: sender,
        },
        &mut output,
    );
    assert!(result.is_err(), "an overload closes as a failure");
    let replies = unframe(&output.written);
    assert_eq!(replies.last().unwrap()["error"]["code"], json!(-32000));
}
