use std::collections::{HashMap, VecDeque};
use std::fmt;
use std::io::{BufRead, Write};
use std::sync::{Arc, Condvar, Mutex};

use serde_json::{Value, json};
use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CancellationHandle, CompilerError, CompilerRequest};

use crate::queries::{QueryError, prepare_query_error};
use crate::wire::{DetailedLine, LineEnding, MAX_MESSAGE_BYTES};

const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_QUEUED_FRAMES: usize = 64;
const MAX_QUEUED_MESSAGE_BYTES: usize = MAX_MESSAGE_BYTES;

pub(super) struct MessageParts {
    pub(super) id: Option<Value>,
    pub(super) method: String,
    pub(super) params: Value,
}

pub(super) struct MessageError {
    pub(super) id: Value,
    pub(super) code: i32,
    pub(super) message: &'static str,
}

pub(super) struct Frames {
    queue: Arc<FrameQueue>,
}

impl Frames {
    pub(super) fn recv(&self) -> Frame {
        let mut state = self.queue.state.lock().expect("LSP frame queue");
        loop {
            if let Some(frame) = state.frames.pop_front() {
                state.message_bytes -= frame.message_bytes();
                return frame;
            }
            if state.overloaded && !state.overload_delivered {
                state.overload_delivered = true;
                state.closed = true;
                return Frame::Overloaded;
            }
            if let Some(frame) = state.terminal.take() {
                return frame;
            }
            if state.closed {
                return Frame::Eof;
            }
            state = self.queue.ready.wait(state).expect("LSP frame queue");
        }
    }
}

impl Drop for Frames {
    fn drop(&mut self) {
        let mut state = self.queue.state.lock().expect("LSP frame queue");
        state.receiver_open = false;
        self.queue.ready.notify_all();
    }
}

struct FrameWriter {
    queue: Arc<FrameQueue>,
}

impl FrameWriter {
    fn deliver(&self, frame: Frame, cancellations: &Cancellations) -> bool {
        let cancel = match &frame {
            Frame::Message(message, _) => Cancellations::cancel_key(message),
            _ => None,
        };
        let request = match (&frame, &cancel) {
            (Frame::Message(message, _), None) => Cancellations::request_key(message),
            _ => None,
        };
        let terminal = !matches!(frame, Frame::Message(_, _) | Frame::Malformed(_));
        let mut state = self.queue.state.lock().expect("LSP frame queue");
        if !state.receiver_open {
            return false;
        }
        if let Some(cancel) = cancel {
            drop(state);
            cancellations.cancel(cancel);
            return true;
        }
        if terminal {
            if !state.overloaded {
                state.terminal = Some(frame);
            }
            state.closed = true;
            self.queue.ready.notify_all();
            return false;
        }
        if state.overloaded {
            return true;
        }
        let bytes = frame.message_bytes();
        let admitted_bytes = state.message_bytes.checked_add(bytes);
        if state.frames.len() >= self.queue.frame_limit
            || admitted_bytes.is_none_or(|bytes| bytes > self.queue.byte_limit)
        {
            state.overloaded = true;
            self.queue.ready.notify_all();
            return true;
        }
        if let Some(request) = request {
            cancellations.admit(request);
        }
        state.message_bytes = admitted_bytes.expect("checked frame bytes");
        state.frames.push_back(frame);
        self.queue.ready.notify_one();
        true
    }
}

impl Drop for FrameWriter {
    fn drop(&mut self) {
        let mut state = self.queue.state.lock().expect("LSP frame queue");
        state.closed = true;
        self.queue.ready.notify_all();
    }
}

struct FrameQueue {
    state: Mutex<FrameQueueState>,
    ready: Condvar,
    frame_limit: usize,
    byte_limit: usize,
}

#[derive(Default)]
struct FrameQueueState {
    frames: VecDeque<Frame>,
    message_bytes: usize,
    terminal: Option<Frame>,
    overloaded: bool,
    overload_delivered: bool,
    closed: bool,
    receiver_open: bool,
}

/// Cancellations, applied by the reader thread to the request the main loop is
/// answering or remembered for one it has not reached yet. A cancellation for
/// a request that already finished, or that never arrived, is ignored.
#[derive(Default)]
pub(super) struct Cancellations {
    state: Mutex<CancellationState>,
}

impl Cancellations {
    #[cfg(test)]
    pub(super) fn observe(&self, message: &Value) {
        if let Some(key) = Self::cancel_key(message) {
            self.cancel(key);
        } else if let Some(key) = Self::request_key(message) {
            self.admit(key);
        }
    }

    pub(super) fn queued(&self, id: &Value) -> QueuedRequest<'_> {
        QueuedRequest {
            cancellations: self,
            key: id.to_string(),
            active: true,
        }
    }

    #[cfg(test)]
    pub(super) fn dequeue(&self, id: &Value) -> bool {
        let mut state = self.state.lock().expect("cancellation state");
        state.queued.remove(&id.to_string()) == Some(true)
    }

    #[cfg(test)]
    pub(super) fn begin(&self, id: &Value, handle: CancellationHandle) -> InFlight<'_> {
        self.queued(id)
            .begin(handle)
            .expect("an unadmitted test request cannot already be cancelled")
    }

    fn cancel_key(message: &Value) -> Option<String> {
        let object = message.as_object()?;
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || object.get("method").and_then(Value::as_str) != Some("$/cancelRequest")
            || object.contains_key("id")
        {
            return None;
        }
        let params = object.get("params")?.as_object()?;
        let id = params.get("id")?;
        valid_request_id(id).then(|| id.to_string())
    }

    fn cancel(&self, key: String) {
        let cancel = {
            let mut state = self.state.lock().expect("cancellation state");
            match &state.in_flight {
                Some((current, handle)) if *current == key => Some(handle.clone()),
                _ => {
                    if let Some(cancelled) = state.queued.get_mut(&key) {
                        *cancelled = true;
                    }
                    None
                }
            }
        };
        // A handle names one compiler operation, so a cancellation that loses
        // the race with retirement reaches a finished operation, never the next.
        if let Some(handle) = cancel {
            handle.cancel();
        }
    }

    fn request_key(message: &Value) -> Option<String> {
        let object = message.as_object()?;
        if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0")
            || !object.get("method").is_some_and(Value::is_string)
        {
            return None;
        }
        let id = object.get("id")?;
        valid_request_id(id).then(|| id.to_string())
    }

    fn admit(&self, key: String) {
        self.state
            .lock()
            .expect("cancellation state")
            .queued
            .insert(key, false);
    }
}

#[derive(Default)]
struct CancellationState {
    /// Requests handed to the main loop and not begun, with whether a
    /// cancellation has already arrived for each.
    queued: HashMap<String, bool>,
    in_flight: Option<(String, CancellationHandle)>,
}

pub(super) struct QueuedRequest<'cancellations> {
    cancellations: &'cancellations Cancellations,
    key: String,
    active: bool,
}

impl<'cancellations> QueuedRequest<'cancellations> {
    pub(super) fn begin(
        mut self,
        handle: CancellationHandle,
    ) -> Result<InFlight<'cancellations>, ()> {
        let mut state = self.cancellations.state.lock().expect("cancellation state");
        let cancelled = state.queued.remove(&self.key) == Some(true);
        self.active = false;
        if cancelled {
            return Err(());
        }
        state.in_flight = Some((self.key.clone(), handle));
        Ok(InFlight {
            cancellations: self.cancellations,
        })
    }
}

impl Drop for QueuedRequest<'_> {
    fn drop(&mut self) {
        if self.active {
            self.cancellations
                .state
                .lock()
                .expect("cancellation state")
                .queued
                .remove(&self.key);
        }
    }
}

/// The request the main loop is answering; dropping it ends its cancellation
/// window.
pub(super) struct InFlight<'cancellations> {
    cancellations: &'cancellations Cancellations,
}

impl Drop for InFlight<'_> {
    fn drop(&mut self) {
        self.cancellations
            .state
            .lock()
            .expect("cancellation state")
            .in_flight = None;
    }
}

pub(super) enum Frame {
    Message(Value, usize),
    Eof,
    Malformed(String),
    Unrecoverable(String),
    Overloaded,
    Io(std::io::Error),
}

impl Frame {
    fn message_bytes(&self) -> usize {
        match self {
            Self::Message(_, bytes) => *bytes,
            _ => 0,
        }
    }
}

#[derive(serde::Serialize)]
pub(super) struct Reply<'id, T: ?Sized> {
    pub(super) id: &'id Value,
    pub(super) jsonrpc: &'static str,
    pub(super) result: &'id T,
}

#[derive(serde::Serialize)]
pub(super) struct Notification<'method, T: ?Sized> {
    pub(super) jsonrpc: &'static str,
    pub(super) method: &'method str,
    pub(super) params: &'method T,
}

#[derive(serde::Serialize)]
pub(super) struct ShowMessage<'message> {
    pub(super) message: &'message str,
    #[serde(rename = "type")]
    pub(super) kind: u8,
}

#[derive(serde::Serialize)]
#[serde(bound(serialize = "E: std::fmt::Display"))]
struct DisplayShowMessage<'message, E: std::fmt::Display + ?Sized> {
    message: DisplayText<'message, E>,
    #[serde(rename = "type")]
    kind: u8,
}

struct ContextualQueryFailure<'context> {
    context: &'context str,
    failure: &'context QueryError,
}

impl fmt::Display for ContextualQueryFailure<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "Wizzy: {}: {}", self.context, self.failure)
    }
}

#[derive(serde::Serialize)]
struct PlainErrorReply<'error> {
    error: PlainError<'error>,
    id: &'error Value,
    jsonrpc: &'static str,
}

#[derive(serde::Serialize)]
struct PlainError<'message> {
    code: i32,
    message: &'message str,
}

#[derive(serde::Serialize)]
struct ErrorReply<'error, E: std::fmt::Display + ?Sized> {
    error: PublishedError<'error, E>,
    id: &'error Value,
    jsonrpc: &'static str,
}

#[derive(serde::Serialize)]
struct PublishedError<'data, E: std::fmt::Display + ?Sized> {
    code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<&'data E>,
    message: DisplayText<'data, E>,
}

struct DisplayText<'value, E: ?Sized>(&'value E);

impl<E: std::fmt::Display + ?Sized> serde::Serialize for DisplayText<'_, E> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self.0)
    }
}

pub(super) trait LspFailure: serde::Serialize + std::fmt::Display {
    fn has_data(&self) -> bool {
        false
    }

    fn response_code(&self, fallback: i32) -> i32 {
        fallback
    }
}

impl LspFailure for str {}

impl LspFailure for String {}

impl LspFailure for CompilerError {
    fn has_data(&self) -> bool {
        true
    }

    fn response_code(&self, fallback: i32) -> i32 {
        if matches!(self, Self::Cancelled) {
            -32800
        } else {
            fallback
        }
    }
}

impl LspFailure for QueryError {
    fn has_data(&self) -> bool {
        matches!(
            self,
            Self::Compiler(
                CompilerError::BudgetExceeded { .. }
                    | CompilerError::Cancelled
                    | CompilerError::AllocationFailed
                    | CompilerError::Invalidated
                    | CompilerError::UnsupportedLimits { .. }
            )
        )
    }

    fn response_code(&self, fallback: i32) -> i32 {
        if matches!(self, Self::Compiler(CompilerError::Cancelled)) {
            -32800
        } else {
            fallback
        }
    }
}

#[derive(Default)]
struct FrameHeaders {
    length: Option<u64>,
    saw_length: bool,
    saw_content_type: bool,
    ambiguous_length: bool,
    malformed: Option<String>,
}

impl FrameHeaders {
    fn record_line(&mut self, line: &[u8]) {
        if !line.is_ascii() {
            self.malformed
                .get_or_insert_with(|| "an LSP header is not ASCII".to_string());
            return;
        }
        let line = std::str::from_utf8(line).expect("ASCII is UTF-8");
        let Some((name, value)) = line.split_once(':') else {
            self.malformed
                .get_or_insert_with(|| "an LSP header needs a `:` separator".to_string());
            return;
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            let parsed = (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| value.parse::<u64>().ok())
                .flatten();
            if self.saw_length {
                self.ambiguous_length |= parsed != self.length;
                self.malformed.get_or_insert_with(|| {
                    "an LSP message has more than one Content-Length header".to_string()
                });
            } else {
                self.saw_length = true;
                self.length = parsed;
                if parsed.is_none() {
                    self.malformed.get_or_insert_with(|| {
                        "the LSP Content-Length is not an unsigned decimal integer".to_string()
                    });
                }
            }
        } else if name.eq_ignore_ascii_case("Content-Type") {
            if self.saw_content_type {
                self.malformed.get_or_insert_with(|| {
                    "an LSP message has more than one Content-Type header".to_string()
                });
            } else {
                self.saw_content_type = true;
                if let Err(message) = validate_content_type(value.trim()) {
                    self.malformed.get_or_insert(message);
                }
            }
        }
    }
}

/// Reads frames on their own thread so a `$/cancelRequest` reaches the request
/// being answered instead of waiting behind it. The thread ends with the
/// input; a server that leaves on `exit` leaves it blocked on stdin.
pub(super) fn read_frames(
    mut input: impl BufRead + Send + 'static,
    cancellations: Arc<Cancellations>,
) -> std::io::Result<Frames> {
    let (frames, writer) = frame_queue(MAX_QUEUED_FRAMES, MAX_QUEUED_MESSAGE_BYTES);
    std::thread::Builder::new()
        .name("wzi-lsp-reader".into())
        .spawn(move || {
            loop {
                let frame = read_message(&mut input);
                if !writer.deliver(frame, &cancellations) {
                    return;
                }
            }
        })?;
    Ok(frames)
}

pub(super) fn notification_method(method: &str) -> bool {
    matches!(
        method,
        "initialized"
            | "exit"
            | "$/cancelRequest"
            | "textDocument/didOpen"
            | "textDocument/didChange"
            | "textDocument/didSave"
            | "textDocument/didClose"
    )
}

pub(super) fn request_method(method: &str) -> bool {
    matches!(
        method,
        "initialize"
            | "shutdown"
            | "textDocument/hover"
            | "textDocument/definition"
            | "textDocument/rename"
            | "textDocument/completion"
            | "textDocument/codeAction"
            | "textDocument/formatting"
    )
}

pub(super) fn message_parts(message: Value) -> Result<MessageParts, MessageError> {
    let Value::Object(mut object) = message else {
        return Err(MessageError {
            id: Value::Null,
            code: -32600,
            message: "an LSP message must be an object",
        });
    };
    let id = object.remove("id");
    if id.as_ref().is_some_and(|id| !valid_request_id(id)) {
        return Err(MessageError {
            id: Value::Null,
            code: -32600,
            message: "an LSP request id must be a string or signed 32-bit integer",
        });
    }
    let error_id = id.clone().unwrap_or(Value::Null);
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err(MessageError {
            id: error_id,
            code: -32600,
            message: "an LSP message needs jsonrpc 2.0",
        });
    }
    let Some(method) = object.remove("method").and_then(|method| match method {
        Value::String(method) => Some(method),
        _ => None,
    }) else {
        return Err(MessageError {
            id: error_id,
            code: -32600,
            message: "an LSP message needs a string method",
        });
    };
    let params = match object.remove("params") {
        None | Some(Value::Null) => json!({}),
        Some(params) => params,
    };
    Ok(MessageParts { id, method, params })
}

pub(super) fn read_message_with_limits(
    input: &mut dyn BufRead,
    message_limit: usize,
    header_line_limit: usize,
    header_block_limit: usize,
) -> Frame {
    let headers = match read_frame_headers(input, header_line_limit, header_block_limit) {
        Ok(headers) => headers,
        Err(frame) => return frame,
    };
    if headers.ambiguous_length {
        return Frame::Unrecoverable(
            "conflicting Content-Length headers make the frame boundary ambiguous".to_string(),
        );
    }
    let Some(length) = headers.length else {
        return Frame::Unrecoverable(
            headers
                .malformed
                .unwrap_or_else(|| "a message needs a Content-Length header".to_string()),
        );
    };
    if length > MAX_MESSAGE_BYTES as u64 {
        return Frame::Unrecoverable(format!(
            "the LSP message exceeds the {MAX_MESSAGE_BYTES}-byte transport limit"
        ));
    }
    if let Some(why) = headers.malformed {
        return discard_malformed(input, length, why);
    }
    if length > message_limit as u64 {
        return discard_malformed(
            input,
            length,
            format!("the LSP message exceeds the {message_limit}-byte limit"),
        );
    }
    let length = length as usize;
    let mut body = Vec::new();
    if body.try_reserve_exact(length).is_err() {
        return discard_malformed(
            input,
            length as u64,
            "the LSP message cannot be allocated".to_string(),
        );
    }
    body.resize(length, 0);
    if let Err(error) = input.read_exact(&mut body) {
        return if error.kind() == std::io::ErrorKind::UnexpectedEof {
            Frame::Malformed("the message is shorter than its Content-Length".to_string())
        } else {
            Frame::Io(error)
        };
    }
    match serde_json::from_slice(&body) {
        Ok(value) => Frame::Message(value, length),
        Err(_) => Frame::Malformed("the message body is not JSON".to_string()),
    }
}

pub(super) fn publish_reply<T: serde::Serialize>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    result: T,
) -> std::io::Result<()> {
    let prepared = prepare_reply(request, id.as_ref(), &result).and_then(|body| {
        request.try_publish()?;
        Ok(body)
    });
    match prepared {
        Ok(Some(body)) => write_prepared_message(out, &body),
        Ok(None) => Ok(()),
        Err(error) => request_failed(out, id, &error),
    }
}

pub(super) fn prepare_reply<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: Option<&Value>,
    result: &T,
) -> Result<Option<String>, QueryError> {
    id.map(|id| {
        prepare_json(
            request,
            &Reply {
                id,
                jsonrpc: "2.0",
                result,
            },
        )
        .map_err(QueryError::from)
    })
    .transpose()
}

pub(super) fn publish_temporary_reply<T: RetireWithRequest>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    value: T,
    prepare: impl FnOnce(&T, Option<&Value>) -> Result<Option<String>, QueryError>,
) -> std::io::Result<()> {
    let response = prepare(&value, id.as_ref());
    let prepared = value
        .retire_with_request(request)
        .map_err(QueryError::from)
        .and(response)
        .and_then(|body| {
            request.try_publish()?;
            Ok(body)
        });
    match prepared {
        Ok(Some(body)) => write_prepared_message(out, &body),
        Ok(None) => Ok(()),
        Err(error) => publish_query_request_failed(out, request, id, error),
    }
}

pub(super) fn reply<T: serde::Serialize>(
    out: &mut dyn Write,
    id: Option<Value>,
    result: T,
) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_message(
        out,
        &Reply {
            id: &id,
            jsonrpc: "2.0",
            result: &result,
        },
    )
}

pub(super) fn request_failed<E: LspFailure + ?Sized>(
    out: &mut dyn Write,
    id: Option<Value>,
    failure: &E,
) -> std::io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    write_message(
        out,
        &ErrorReply {
            error: PublishedError {
                code: failure.response_code(-32803),
                data: failure.has_data().then_some(failure),
                message: DisplayText(failure),
            },
            id: &id,
            jsonrpc: "2.0",
        },
    )
}

pub(super) fn error(
    out: &mut dyn Write,
    id: &Value,
    code: i32,
    message: &str,
) -> std::io::Result<()> {
    write_message(
        out,
        &PlainErrorReply {
            error: PlainError { code, message },
            id,
            jsonrpc: "2.0",
        },
    )
}

pub(super) fn publish_request_failed<E: LspFailure + ?Sized>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: &E,
) -> std::io::Result<()> {
    publish_failure(out, request, id, -32803, failure)
}

pub(super) fn publish_query_failed(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: QueryError,
) -> std::io::Result<()> {
    publish_owned_query_failure(out, request, id, -32602, failure)
}

pub(super) fn publish_query_request_failed(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: QueryError,
) -> std::io::Result<()> {
    publish_owned_query_failure(out, request, id, -32803, failure)
}

pub(super) fn publish_notification_failure(
    out: &mut dyn Write,
    request: &CompilerRequest,
    context: &str,
    failure: QueryError,
) -> std::io::Result<()> {
    let prepared = prepare_query_error(request, failure, |failure| {
        let message = ContextualQueryFailure { context, failure };
        Ok(prepare_json(
            request,
            &Notification {
                jsonrpc: "2.0",
                method: "window/showMessage",
                params: &DisplayShowMessage {
                    message: DisplayText(&message),
                    kind: 1,
                },
            },
        )?)
    });
    let prepared = request
        .try_publish()
        .map_err(QueryError::from)
        .and(prepared);
    match prepared {
        Ok(body) => write_prepared_message(out, &body),
        Err(failure) => {
            let message = ContextualQueryFailure {
                context,
                failure: &failure,
            };
            notify(
                out,
                "window/showMessage",
                &DisplayShowMessage {
                    message: DisplayText(&message),
                    kind: 1,
                },
            )
        }
    }
}

pub(super) fn prepare_json<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    value: &T,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_json(value)?;
    answer.finish()
}

pub(super) fn write_prepared_message(out: &mut dyn Write, body: &str) -> std::io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

pub(super) fn show_error(out: &mut dyn Write, message: &str) -> std::io::Result<()> {
    let message = format!("Wizzy: {message}");
    notify(
        out,
        "window/showMessage",
        &ShowMessage {
            message: &message,
            kind: 1,
        },
    )
}

fn valid_request_id(id: &Value) -> bool {
    id.is_string()
        || id
            .as_i64()
            .and_then(|number| i32::try_from(number).ok())
            .is_some()
}

fn validate_content_type(value: &str) -> Result<(), String> {
    let mut parts = value.split(';');
    let media_type = parts.next().unwrap_or_default().trim();
    if !media_type.eq_ignore_ascii_case("application/vscode-jsonrpc") {
        return Err("the LSP Content-Type must be application/vscode-jsonrpc".to_string());
    }
    let mut saw_charset = false;
    for parameter in parts {
        let Some((name, value)) = parameter.split_once('=') else {
            return Err("the LSP Content-Type has an invalid parameter".to_string());
        };
        if !name.trim().eq_ignore_ascii_case("charset") {
            continue;
        }
        if saw_charset {
            return Err("the LSP Content-Type has more than one charset".to_string());
        }
        saw_charset = true;
        let charset = value.trim();
        let charset = if let Some(charset) = charset.strip_prefix('"') {
            charset
                .strip_suffix('"')
                .filter(|value| !value.contains('"'))
                .ok_or_else(|| "the LSP Content-Type charset has invalid quoting".to_string())?
        } else if charset.contains('"') {
            return Err("the LSP Content-Type charset has invalid quoting".to_string());
        } else {
            charset
        };
        if !charset.eq_ignore_ascii_case("utf-8") && !charset.eq_ignore_ascii_case("utf8") {
            return Err("the LSP Content-Type charset must be UTF-8".to_string());
        }
    }
    Ok(())
}

fn frame_queue(frame_limit: usize, byte_limit: usize) -> (Frames, FrameWriter) {
    let queue = Arc::new(FrameQueue {
        state: Mutex::new(FrameQueueState {
            receiver_open: true,
            ..FrameQueueState::default()
        }),
        ready: Condvar::new(),
        frame_limit,
        byte_limit,
    });
    (
        Frames {
            queue: Arc::clone(&queue),
        },
        FrameWriter { queue },
    )
}

fn read_message(input: &mut dyn BufRead) -> Frame {
    read_message_with_limits(
        input,
        MAX_MESSAGE_BYTES,
        MAX_HEADER_LINE_BYTES,
        MAX_HEADER_BYTES,
    )
}

fn read_frame_headers(
    input: &mut dyn BufRead,
    header_line_limit: usize,
    header_block_limit: usize,
) -> Result<FrameHeaders, Frame> {
    let mut headers = FrameHeaders::default();
    let mut header_bytes = 0usize;
    let mut saw_header = false;
    loop {
        let (line, ending) =
            match crate::wire::read_line_with_limit_and_ending(input, header_line_limit) {
                Ok(DetailedLine::Bytes(line, ending)) => (line, ending),
                Ok(DetailedLine::Eof) if !saw_header => return Err(Frame::Eof),
                Ok(DetailedLine::Eof) => {
                    return Err(Frame::Malformed(
                        "the LSP headers have no terminating blank line".into(),
                    ));
                }
                Ok(DetailedLine::TooLong) => {
                    return Err(Frame::Unrecoverable(format!(
                        "an LSP header exceeds the {header_line_limit}-byte limit"
                    )));
                }
                Err(error) => return Err(Frame::Io(error)),
            };
        saw_header = true;
        if ending != LineEnding::CrLf {
            headers
                .malformed
                .get_or_insert_with(|| "every LSP header line must end with CRLF".to_string());
        }
        header_bytes = header_bytes.saturating_add(line.len() + ending.byte_len());
        if header_bytes > header_block_limit {
            headers.malformed.get_or_insert_with(|| {
                format!("LSP headers exceed the {header_block_limit}-byte limit")
            });
        }
        if header_bytes > MAX_HEADER_BYTES {
            return Err(Frame::Unrecoverable(format!(
                "LSP headers exceed the {MAX_HEADER_BYTES}-byte transport limit"
            )));
        }
        if line.is_empty() {
            break;
        }
        headers.record_line(&line);
    }
    Ok(headers)
}

fn discard_malformed(input: &mut dyn BufRead, length: u64, why: String) -> Frame {
    match discard_exact(input, length) {
        Ok(true) => Frame::Malformed(why),
        Ok(false) => Frame::Malformed("the message is shorter than its Content-Length".to_string()),
        Err(error) => Frame::Io(error),
    }
}

fn write_message<T: serde::Serialize + ?Sized>(
    out: &mut dyn Write,
    payload: &T,
) -> std::io::Result<()> {
    let body = serde_json::to_string(payload).map_err(std::io::Error::other)?;
    write_prepared_message(out, &body)
}

fn publish_failure<E: LspFailure + ?Sized>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    code: i32,
    failure: &E,
) -> std::io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    let prepared = (|| -> Result<String, QueryError> {
        request.poll()?;
        let body = prepare_json(
            request,
            &ErrorReply {
                error: PublishedError {
                    code: failure.response_code(code),
                    data: failure.has_data().then_some(failure),
                    message: DisplayText(failure),
                },
                id: &id,
                jsonrpc: "2.0",
            },
        )?;
        request.try_publish()?;
        Ok(body)
    })();
    match prepared {
        Ok(body) => write_prepared_message(out, &body),
        Err(error) => request_failed(out, Some(id), &error),
    }
}

fn publish_owned_query_failure(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    request_code: i32,
    failure: QueryError,
) -> std::io::Result<()> {
    let Some(id) = id else {
        if failure.retire_with_request(request).is_ok() {
            let _ = request.try_publish();
        }
        return Ok(());
    };
    let prepared = prepare_query_error(request, failure, |failure| {
        let code = match failure {
            QueryError::Request(_) => request_code,
            QueryError::Compiler(_) => failure.response_code(-32803),
        };
        Ok(prepare_json(
            request,
            &ErrorReply {
                error: PublishedError {
                    code,
                    data: failure.has_data().then_some(failure),
                    message: DisplayText(failure),
                },
                id: &id,
                jsonrpc: "2.0",
            },
        )?)
    })
    .and_then(|body| {
        request.try_publish()?;
        Ok(body)
    });
    match prepared {
        Ok(body) => write_prepared_message(out, &body),
        Err(error) => request_failed(out, Some(id), &error),
    }
}

fn notify<T: serde::Serialize + ?Sized>(
    out: &mut dyn Write,
    method: &str,
    params: &T,
) -> std::io::Result<()> {
    write_message(
        out,
        &Notification {
            jsonrpc: "2.0",
            method,
            params,
        },
    )
}

fn discard_exact(input: &mut dyn BufRead, mut remaining: u64) -> std::io::Result<bool> {
    while remaining > 0 {
        let available = input.fill_buf()?;
        if available.is_empty() {
            return Ok(false);
        }
        let wanted = usize::try_from(remaining).unwrap_or(usize::MAX);
        let consumed = available.len().min(wanted);
        input.consume(consumed);
        remaining -= consumed as u64;
    }
    Ok(true)
}

#[cfg(test)]
#[path = "transport/tests.rs"]
mod tests;
