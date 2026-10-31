use std::fmt;
use std::io::Write;

use serde_json::{Value, json};
use wizc::compiler_control::CompilerRequest;

use crate::queries::{QueryError, prepare_query_error};

use super::server_info;

#[derive(serde::Serialize)]
struct LegacyToolReply<'id, T: ?Sized> {
    id: &'id Value,
    jsonrpc: &'static str,
    result: ToolResult<'id, T>,
}

#[derive(serde::Serialize)]
struct ModernToolReply<'id, T: ?Sized> {
    id: &'id Value,
    jsonrpc: &'static str,
    result: ModernToolResult<'id, T>,
}

#[derive(serde::Serialize)]
struct LegacyToolFailureReply<'id> {
    id: &'id Value,
    jsonrpc: &'static str,
    result: ToolFailureResult<'id>,
}

#[derive(serde::Serialize)]
struct ModernToolFailureReply<'id> {
    id: &'id Value,
    jsonrpc: &'static str,
    result: ModernToolFailureResult<'id>,
}

#[derive(serde::Serialize)]
struct ToolResult<'content, T: ?Sized> {
    content: [ToolContent<'content, T>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "structuredContent")]
    structured_content: &'content T,
}

#[derive(serde::Serialize)]
struct ModernToolResult<'content, T: ?Sized> {
    #[serde(rename = "_meta")]
    meta: ToolMetadata,
    content: [ToolContent<'content, T>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "resultType")]
    result_type: &'static str,
    #[serde(rename = "structuredContent")]
    structured_content: &'content T,
}

#[derive(serde::Serialize)]
struct ToolFailureResult<'content> {
    content: [ToolFailureContent<'content>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "structuredContent")]
    structured_content: StructuredToolError<'content>,
}

#[derive(serde::Serialize)]
struct ModernToolFailureResult<'content> {
    #[serde(rename = "_meta")]
    meta: ToolMetadata,
    content: [ToolFailureContent<'content>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "resultType")]
    result_type: &'static str,
    #[serde(rename = "structuredContent")]
    structured_content: StructuredToolError<'content>,
}

#[derive(serde::Serialize)]
struct ToolFailureContent<'text> {
    text: DisplayError<'text>,
    #[serde(rename = "type")]
    kind: &'static str,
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
struct ToolContent<'text, T: ?Sized> {
    text: PrettyJson<'text, T>,
    #[serde(rename = "type")]
    kind: &'static str,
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
        let result = self
            .0
            .serialize(&mut serde_json::Serializer::pretty(&mut writer))
            .map_err(|_| fmt::Error);
        result.and_then(|()| writer.finish())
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

    pub(super) fn finish(&self) -> std::fmt::Result {
        if self.pending_len == 0 {
            Ok(())
        } else {
            Err(std::fmt::Error)
        }
    }
}

impl<W: std::fmt::Write + ?Sized> std::io::Write for Utf8FormatWriter<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        let mut index = 0;
        while self.pending_len != 0 && index < bytes.len() {
            self.pending[self.pending_len] = bytes[index];
            self.pending_len += 1;
            index += 1;
            match std::str::from_utf8(&self.pending[..self.pending_len]) {
                Ok(text) => {
                    self.output.write_str(text).map_err(std::io::Error::other)?;
                    self.pending_len = 0;
                }
                Err(error) if error.error_len().is_none() && self.pending_len < 4 => {}
                Err(_) => return Err(std::io::Error::other("JSON serializer wrote invalid UTF-8")),
            }
        }
        if self.pending_len != 0 {
            return Ok(bytes.len());
        }

        let remaining = &bytes[index..];
        match std::str::from_utf8(remaining) {
            Ok(text) => self.output.write_str(text).map_err(std::io::Error::other)?,
            Err(error) => {
                let valid = error.valid_up_to();
                if valid != 0 {
                    self.output
                        .write_str(std::str::from_utf8(&remaining[..valid]).expect("valid prefix"))
                        .map_err(std::io::Error::other)?;
                }
                if error.error_len().is_some() {
                    return Err(std::io::Error::other("JSON serializer wrote invalid UTF-8"));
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
            Err(std::io::Error::other(
                "JSON serializer ended with incomplete UTF-8",
            ))
        }
    }
}

pub(super) fn publish_legacy_tool_error(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    let prepared = prepare_query_error(request, error, |error| {
        prepare_legacy_tool_error(request, id, error)
    })
    .and_then(|payload| {
        request.try_publish()?;
        Ok(payload)
    });
    match prepared {
        Ok(payload) => write_line(out, &payload),
        Err(refusal) => reply_legacy(out, Some(id.clone()), tool_error(refusal)),
    }
}

pub(super) fn publish_modern_tool_error(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    let prepared = prepare_query_error(request, error, |error| {
        prepare_modern_tool_error(request, id, error)
    })
    .and_then(|payload| {
        request.try_publish()?;
        Ok(payload)
    });
    match prepared {
        Ok(payload) => write_line(out, &payload),
        Err(refusal) => reply_modern(out, Some(id.clone()), tool_error(refusal)),
    }
}

pub(super) fn prepare_legacy_tool_response<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    value: &T,
) -> Result<String, QueryError> {
    let mut answer = request.answer()?;
    answer.push_json(&LegacyToolReply {
        id,
        jsonrpc: "2.0",
        result: ToolResult {
            content: [ToolContent {
                text: PrettyJson(value),
                kind: "text",
            }],
            is_error: false,
            structured_content: value,
        },
    })?;
    Ok(answer.finish()?)
}

pub(super) fn prepare_modern_tool_response<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    value: &T,
) -> Result<String, QueryError> {
    let mut answer = request.answer()?;
    answer.push_json(&ModernToolReply {
        id,
        jsonrpc: "2.0",
        result: ModernToolResult {
            meta: ToolMetadata {
                server_info: ToolServerInfo {
                    name: "wzi",
                    title: "Wizzy compiler",
                    version: env!("CARGO_PKG_VERSION"),
                },
            },
            content: [ToolContent {
                text: PrettyJson(value),
                kind: "text",
            }],
            is_error: false,
            result_type: "complete",
            structured_content: value,
        },
    })?;
    Ok(answer.finish()?)
}

pub(super) fn reply_legacy(
    out: &mut dyn Write,
    id: Option<Value>,
    result: Value,
) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

pub(super) fn reply_modern(
    out: &mut dyn Write,
    id: Option<Value>,
    result: Value,
) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(out, &modern_payload(&id, result)?)
}

pub(super) fn modern_payload(id: &Value, mut result: Value) -> std::io::Result<Value> {
    let object = result.as_object_mut().ok_or_else(|| {
        std::io::Error::new(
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
            std::io::Error::new(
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

pub(super) fn write_error(
    out: &mut dyn Write,
    id: Value,
    code: i32,
    message: impl Into<String>,
) -> std::io::Result<()> {
    let mut payload = json!({
        "jsonrpc": "2.0",
        "error": { "code": code, "message": message.into() },
    });
    if !id.is_null() {
        payload["id"] = id;
    }
    write_line(out, &payload)
}

pub(super) fn write_error_data(
    out: &mut dyn Write,
    id: Value,
    code: i32,
    message: impl Into<String>,
    data: Value,
) -> std::io::Result<()> {
    let mut payload = json!({
        "jsonrpc": "2.0",
        "error": {
            "code": code,
            "message": message.into(),
            "data": data,
        },
    });
    if !id.is_null() {
        payload["id"] = id;
    }
    write_line(out, &payload)
}

pub(super) fn write_line<T: std::fmt::Display + ?Sized>(
    out: &mut dyn Write,
    payload: &T,
) -> std::io::Result<()> {
    writeln!(out, "{payload}")?;
    out.flush()
}

fn prepare_legacy_tool_error(
    request: &CompilerRequest,
    id: &Value,
    error: &QueryError,
) -> Result<String, QueryError> {
    let mut answer = request.answer()?;
    answer.push_json(&LegacyToolFailureReply {
        id,
        jsonrpc: "2.0",
        result: ToolFailureResult {
            content: [ToolFailureContent {
                text: DisplayError(error),
                kind: "text",
            }],
            is_error: true,
            structured_content: StructuredToolError { error },
        },
    })?;
    Ok(answer.finish()?)
}

fn tool_error(error: QueryError) -> Value {
    json!({
        "content": [{ "type": "text", "text": error.to_string() }],
        "structuredContent": { "error": error },
        "isError": true,
    })
}

fn prepare_modern_tool_error(
    request: &CompilerRequest,
    id: &Value,
    error: &QueryError,
) -> Result<String, QueryError> {
    let mut answer = request.answer()?;
    answer.push_json(&ModernToolFailureReply {
        id,
        jsonrpc: "2.0",
        result: ModernToolFailureResult {
            meta: ToolMetadata {
                server_info: ToolServerInfo {
                    name: "wzi",
                    title: "Wizzy compiler",
                    version: env!("CARGO_PKG_VERSION"),
                },
            },
            content: [ToolFailureContent {
                text: DisplayError(error),
                kind: "text",
            }],
            is_error: true,
            result_type: "complete",
            structured_content: StructuredToolError { error },
        },
    })?;
    Ok(answer.finish()?)
}
