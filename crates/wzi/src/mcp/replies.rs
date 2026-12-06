use std::fmt;
use std::io::{ErrorKind, Write};

use serde_json::{Value, json};
use wizc::compiler_control::CompilerRequest;
use wizc::diagnostics::raised;
use wizc::service::{QueryError, prepare_json, prepare_query_error, publish_when_prepared};

use crate::wire::write_line;

const SERVER: ToolServerInfo = ToolServerInfo {
    name: "wzi",
    title: "Wizzy compiler",
    version: env!("CARGO_PKG_VERSION"),
};

#[derive(serde::Serialize)]
struct ToolReply<'id, R> {
    id: &'id Value,
    jsonrpc: &'static str,
    result: R,
}

#[derive(serde::Serialize)]
struct ToolResult<T, S> {
    content: [TextContent<T>; 1],
    #[serde(rename = "isError")]
    failed: bool,
    #[serde(rename = "structuredContent")]
    structured_content: S,
}

#[derive(serde::Serialize)]
struct ModernToolResult<T, S> {
    #[serde(rename = "_meta")]
    meta: ToolMetadata,
    content: [TextContent<T>; 1],
    #[serde(rename = "isError")]
    failed: bool,
    #[serde(rename = "resultType")]
    result_type: &'static str,
    #[serde(rename = "structuredContent")]
    structured_content: S,
}

#[derive(serde::Serialize)]
struct TextContent<T> {
    text: T,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(serde::Serialize)]
struct WrappedAnswer<'value, T: ?Sized> {
    result: &'value T,
}

struct FirstByte(Option<u8>);

impl Write for FirstByte {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0 = bytes.first().copied();
        Err(std::io::Error::other("only the first byte is wanted"))
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

#[derive(serde::Serialize)]
struct StructuredToolError<'error> {
    error: &'error QueryError,
}

struct DisplayError<'query_error>(&'query_error QueryError);

impl serde::Serialize for DisplayError<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self.0)
    }
}

#[derive(serde::Serialize)]
struct ToolMetadata {
    #[serde(rename = "io.modelcontextprotocol/serverInfo")]
    server_info: ToolServerInfo,
}

#[derive(serde::Serialize)]
struct ToolServerInfo {
    name: &'static str,
    title: &'static str,
    version: &'static str,
}

struct PrettyJson<'value, T: ?Sized>(&'value T);

impl<T: serde::Serialize + ?Sized> fmt::Display for PrettyJson<'_, T> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut writer = Utf8FormatWriter::new(formatter);
        let serialized = self
            .0
            .serialize(&mut serde_json::Serializer::pretty(&mut writer))
            .map_err(|_| fmt::Error);
        serialized.and_then(|()| writer.finish())
    }
}

impl<T: serde::Serialize + ?Sized> serde::Serialize for PrettyJson<'_, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

pub(super) struct Utf8FormatWriter<'output, W: ?Sized> {
    output: &'output mut W,
    pending: [u8; 4],
    pending_len: usize,
}

impl<'output, W: ?Sized> Utf8FormatWriter<'output, W> {
    pub(super) fn new(output: &'output mut W) -> Self {
        Self {
            output,
            pending: [0; 4],
            pending_len: 0,
        }
    }

    pub(super) fn finish(&self) -> fmt::Result {
        if self.pending_len == 0 {
            Ok(())
        } else {
            Err(fmt::Error)
        }
    }
}

impl<W: fmt::Write + ?Sized> Write for Utf8FormatWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut index = 0;
        while self.pending_len != 0 && index < bytes.len() {
            self.pending[self.pending_len] = bytes[index];
            self.pending_len += 1;
            index += 1;
            match std::str::from_utf8(&self.pending[..self.pending_len]) {
                Ok(text) => {
                    self.output
                        .write_str(text)
                        .map_err(|error| raised(ErrorKind::Other, error.to_string()))?;
                    self.pending_len = 0;
                }
                Err(error) if error.error_len().is_none() && self.pending_len < 4 => {}
                Err(_) => {
                    return Err(raised(
                        ErrorKind::Other,
                        "JSON serializer wrote invalid UTF-8",
                    ));
                }
            }
        }
        if self.pending_len != 0 {
            return Ok(bytes.len());
        }

        let remaining = &bytes[index..];
        match std::str::from_utf8(remaining) {
            Ok(text) => self
                .output
                .write_str(text)
                .map_err(|error| raised(ErrorKind::Other, error.to_string()))?,
            Err(error) => {
                let valid = error.valid_up_to();
                if valid != 0 {
                    self.output
                        .write_str(std::str::from_utf8(&remaining[..valid]).expect("valid prefix"))
                        .map_err(|error| raised(ErrorKind::Other, error.to_string()))?;
                }
                if error.error_len().is_some() {
                    return Err(raised(
                        ErrorKind::Other,
                        "JSON serializer wrote invalid UTF-8",
                    ));
                }
                let suffix = &remaining[valid..];
                self.pending[..suffix.len()].copy_from_slice(suffix);
                self.pending_len = suffix.len();
            }
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if self.pending_len == 0 {
            Ok(())
        } else {
            Err(raised(
                ErrorKind::Other,
                "JSON serializer ended with incomplete UTF-8",
            ))
        }
    }
}

pub(super) fn publish_legacy_tool_error(
    output: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    publish_tool_error(
        output,
        request,
        id,
        error,
        |error| prepare_legacy_tool_error(request, id, error),
        |output, id, result| reply_legacy(output, Some(id), &result),
    )
}

pub(super) fn publish_modern_tool_error(
    output: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    publish_tool_error(
        output,
        request,
        id,
        error,
        |error| prepare_modern_tool_error(request, id, error),
        reply_modern,
    )
}

// 2025-06-18 and 2025-11-25 declare `structuredContent` an object; earlier versions do not declare it.
pub(super) fn prepare_legacy_tool_response<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    value: &T,
) -> Result<String, QueryError> {
    if serializes_as_object(value) {
        prepare_legacy_object_response(request, id, value)
    } else {
        prepare_legacy_object_response(request, id, &WrappedAnswer { result: value })
    }
}

pub(super) fn prepare_modern_tool_response<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    value: &T,
) -> Result<String, QueryError> {
    prepare_tool_reply(
        request,
        id,
        ModernToolResult {
            meta: ToolMetadata {
                server_info: SERVER,
            },
            content: text_content(PrettyJson(value)),
            failed: false,
            result_type: "complete",
            structured_content: value,
        },
    )
}

pub(super) fn reply_legacy(
    output: &mut dyn Write,
    id: Option<Value>,
    result: &Value,
) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(
        output,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

#[expect(
    clippy::needless_pass_by_value,
    reason = "the error writer it fits gives the legacy reply its id to keep"
)]
pub(super) fn reply_modern(
    output: &mut dyn Write,
    id: Value,
    result: Value,
) -> std::io::Result<()> {
    write_line(output, &modern_payload(&id, result)?)
}

pub(super) fn modern_payload(id: &Value, mut result: Value) -> std::io::Result<Value> {
    let object = result.as_object_mut().ok_or_else(|| {
        raised(
            std::io::ErrorKind::InvalidData,
            "a modern MCP result must be an object",
        )
    })?;
    object.insert("resultType".to_string(), json!("complete"));
    let meta = object
        .entry("_meta".to_string())
        .or_insert_with(|| json!({}))
        .as_object_mut()
        .ok_or_else(|| {
            raised(
                std::io::ErrorKind::InvalidData,
                "modern MCP result metadata must be an object",
            )
        })?;
    meta.insert(
        "io.modelcontextprotocol/serverInfo".to_string(),
        server_info(),
    );
    Ok(json!({ "jsonrpc": "2.0", "id": id, "result": result }))
}

pub(super) fn server_info() -> Value {
    json!({
        "name": SERVER.name,
        "title": SERVER.title,
        "version": SERVER.version,
    })
}

pub(super) fn write_request_error(
    output: &mut dyn Write,
    id: Option<Value>,
    code: i32,
    message: impl Into<String>,
) -> std::io::Result<()> {
    match id {
        Some(id) => write_error(output, id, code, message),
        None => Ok(()),
    }
}

pub(super) fn write_error(
    output: &mut dyn Write,
    id: Value,
    code: i32,
    message: impl Into<String>,
) -> std::io::Result<()> {
    write_error_object(
        output,
        id,
        &json!({ "code": code, "message": message.into() }),
    )
}

pub(super) fn write_error_data(
    output: &mut dyn Write,
    id: Value,
    code: i32,
    message: impl Into<String>,
    data: &Value,
) -> std::io::Result<()> {
    write_error_object(
        output,
        id,
        &json!({
            "code": code,
            "message": message.into(),
            "data": data,
        }),
    )
}

fn publish_tool_error(
    output: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
    prepare: impl FnOnce(&QueryError) -> Result<String, QueryError>,
    reply: fn(&mut dyn Write, Value, Value) -> std::io::Result<()>,
) -> std::io::Result<()> {
    let prepared = publish_when_prepared(request, prepare_query_error(request, error, prepare));
    match prepared {
        Ok(payload) => write_line(output, &payload),
        Err(refusal) => reply(output, id.clone(), tool_error(&refusal)),
    }
}

fn prepare_legacy_tool_error(
    request: &CompilerRequest,
    id: &Value,
    error: &QueryError,
) -> Result<String, QueryError> {
    prepare_tool_reply(
        request,
        id,
        ToolResult {
            content: text_content(DisplayError(error)),
            failed: true,
            structured_content: StructuredToolError { error },
        },
    )
}

fn prepare_modern_tool_error(
    request: &CompilerRequest,
    id: &Value,
    error: &QueryError,
) -> Result<String, QueryError> {
    prepare_tool_reply(
        request,
        id,
        ModernToolResult {
            meta: ToolMetadata {
                server_info: SERVER,
            },
            content: text_content(DisplayError(error)),
            failed: true,
            result_type: "complete",
            structured_content: StructuredToolError { error },
        },
    )
}

fn serializes_as_object<T: serde::Serialize + ?Sized>(value: &T) -> bool {
    let mut first = FirstByte(None);
    let _ = serde_json::to_writer(&mut first, value);
    first.0 == Some(b'{')
}

fn prepare_legacy_object_response<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    value: &T,
) -> Result<String, QueryError> {
    prepare_tool_reply(
        request,
        id,
        ToolResult {
            content: text_content(PrettyJson(value)),
            failed: false,
            structured_content: value,
        },
    )
}

fn prepare_tool_reply<R: serde::Serialize>(
    request: &CompilerRequest,
    id: &Value,
    result: R,
) -> Result<String, QueryError> {
    Ok(prepare_json(
        request,
        &ToolReply {
            id,
            jsonrpc: "2.0",
            result,
        },
    )?)
}

fn text_content<T>(text: T) -> [TextContent<T>; 1] {
    [TextContent { text, kind: "text" }]
}

fn write_error_object(output: &mut dyn Write, id: Value, error: &Value) -> std::io::Result<()> {
    let mut payload = json!({
        "jsonrpc": "2.0",
        "error": error,
    });
    if !id.is_null() {
        payload["id"] = id;
    }
    write_line(output, &payload)
}

fn tool_error(error: &QueryError) -> Value {
    json!({
        "content": [{ "type": "text", "text": error.to_string() }],
        "structuredContent": { "error": error },
        "isError": true,
    })
}
