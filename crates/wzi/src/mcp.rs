//! `wzi mcp`: the Model Context Protocol over the same queries.
//!
//! An agent's loop is generate → compile → read structured diagnostics → fix,
//! so the tools it needs are the ones an IDE needs, in a different envelope
//! ([docs/design/compiler-architecture.md]). Every catalogued compiler question
//! is one entry in [`crate::queries::QUERIES`], so the plain service and MCP tool
//! list stay in lockstep. The modern protocol adds only its explicit workspace
//! release.

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;

use serde::Serialize;
use serde_json::{Value, json};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

use crate::queries::{
    ParamRule, ParamType, QUERIES, Query, QueryAnswer, QueryError, Service, prepare_query_error,
    request_error,
};
use crate::wire::{Line, MAX_MESSAGE_BYTES};

const MODERN_PROTOCOL: &str = "2026-07-28";
const LEGACY_PROTOCOL: &str = "2025-11-25";
const TOOL_LIST_TTL_MS: u64 = 3_600_000;
const MAX_WORKSPACES: usize = 32;
const CLOSE_WORKSPACE: &str = "closeWorkspace";

/// Initialization-era versions this server speaks, newest first.
const LEGACY_PROTOCOLS: &[&str] = &["2025-11-25", "2025-06-18", "2025-03-26", "2024-11-05"];

#[derive(Clone, Copy, PartialEq, Eq)]
enum Phase {
    AwaitingInitialize,
    AwaitingInitialized,
    Ready,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WireEra {
    Undecided,
    Legacy,
    Modern,
}

struct Incoming<'a> {
    id: Option<Value>,
    method: &'a str,
    params: Option<&'a serde_json::Map<String, Value>>,
}

struct Workspace {
    handle: String,
    service: Service,
}

fn add_work(request: &CompilerRequest, left: u64, right: u64) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn workspace_retirement_work(
    request: &CompilerRequest,
    workspace: &Workspace,
) -> Result<u64, CompilerError> {
    request.work(2)?;
    add_work(
        request,
        2,
        workspace.service.retirement_work_with_request(request)?,
    )
}

fn handle_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

struct Workspaces {
    open: Vec<Workspace>,
    /// Where every service made here is confined to.
    root: Arc<wizc::project::ConfinedSourceRoot>,
}

enum ModernMetadataError {
    Invalid(&'static str),
    Unsupported(String),
}

/// Serves an agent, answering only about files under `root`.
#[cfg(test)]
pub fn run(root: &Path, input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), root, input, out)
}

pub fn run_with_profile(
    profile: CompilerProfile,
    root: &Path,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.mcp");
    run_with_limits(
        profile,
        Workspaces::confined(root)?,
        input,
        out,
        MAX_MESSAGE_BYTES,
    )
}

#[cfg(test)]
fn run_with_limit(
    workspaces: Workspaces,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    run_with_limits(
        CompilerProfile::default(),
        workspaces,
        input,
        out,
        message_limit,
    )
}

fn run_with_limits(
    profile: CompilerProfile,
    mut workspaces: Workspaces,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    let mut legacy_service = workspaces.service();
    let mut phase = Phase::AwaitingInitialize;
    let mut era = WireEra::Undecided;
    loop {
        let line = match crate::wire::read_line_with_limit(input, message_limit)? {
            Line::Bytes(line) => line,
            Line::Eof => return Ok(()),
            Line::TooLong => {
                write_error(
                    out,
                    Value::Null,
                    -32700,
                    format!("message exceeds the {message_limit}-byte limit"),
                )?;
                continue;
            }
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let message: Value = match serde_json::from_slice(&line) {
            Ok(message) => message,
            Err(error) => {
                write_error(out, Value::Null, -32700, format!("parse error: {error}"))?;
                continue;
            }
        };
        let error_id = readable_id(&message).cloned().unwrap_or(Value::Null);
        let incoming = match parse_incoming(&message) {
            Ok(incoming) => incoming,
            Err(message) => {
                write_error(out, error_id, -32600, message)?;
                continue;
            }
        };
        if incoming.method == "notifications/cancelled" {
            if let Some(id) = incoming.id {
                write_error(out, id, -32600, "cancelled is a notification")?;
            }
            continue;
        }
        let modern_attempt = is_modern_attempt(&incoming);
        if incoming.method == "initialize" && era != WireEra::Modern && !modern_attempt {
            if initialize_legacy(out, incoming, &mut phase)? {
                era = WireEra::Legacy;
            }
            continue;
        }
        if incoming.method == "notifications/initialized"
            && era != WireEra::Modern
            && !modern_attempt
        {
            initialized_legacy(out, incoming, &mut phase)?;
            continue;
        }
        if era == WireEra::Legacy && modern_attempt {
            if let Some(id) = incoming.id {
                write_error(out, id, -32600, "the stdio process uses the legacy MCP era")?;
            }
            continue;
        }
        if era == WireEra::Modern || modern_attempt {
            let Some(id) = incoming.id.clone() else {
                continue;
            };
            match validate_modern_metadata(incoming.params) {
                Ok(()) => {
                    era = WireEra::Modern;
                    dispatch_modern(profile, out, incoming, &mut workspaces)?;
                }
                Err(ModernMetadataError::Invalid(message)) => {
                    if has_modern_protocol_field(&incoming) {
                        era = WireEra::Modern;
                    }
                    write_error(out, id, -32602, message)?;
                }
                Err(ModernMetadataError::Unsupported(requested)) => {
                    era = WireEra::Modern;
                    write_error_data(
                        out,
                        id,
                        -32022,
                        "Unsupported protocol version",
                        json!({
                            "supported": [MODERN_PROTOCOL],
                            "requested": requested,
                        }),
                    )?;
                }
            }
        } else {
            dispatch_legacy(profile, out, incoming, phase, &mut legacy_service)?;
        }
    }
}

fn initialize_legacy(
    out: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: &mut Phase,
) -> std::io::Result<bool> {
    let Some(id) = incoming.id else {
        return Ok(false);
    };
    if *phase != Phase::AwaitingInitialize {
        write_error(out, id, -32600, "initialize may be sent exactly once")?;
        return Ok(false);
    }
    let asked = match initialize_version(incoming.params) {
        Ok(version) => version,
        Err(message) => {
            write_error(out, id, -32602, message)?;
            return Ok(false);
        }
    };
    let speaking = if LEGACY_PROTOCOLS.contains(&asked) {
        asked
    } else {
        LEGACY_PROTOCOL
    };
    reply_legacy(
        out,
        Some(id),
        json!({
            "protocolVersion": speaking,
            "capabilities": { "tools": { "listChanged": false } },
            "serverInfo": server_info(),
            "instructions": "Ask the Wizzy compiler what it knows. Call `open` with a project \
                             `root` for semantic rename, or with a loose `file` for file-local \
                             queries; then ask `diagnostics`, `typeAt`, `allowedEffects`, \
                             `symbols`, `rename`, or `explain`.",
        }),
    )?;
    *phase = Phase::AwaitingInitialized;
    Ok(true)
}

fn initialized_legacy(
    out: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: &mut Phase,
) -> std::io::Result<()> {
    if incoming.id.is_none() && *phase == Phase::AwaitingInitialized {
        *phase = Phase::Ready;
        Ok(())
    } else if let Some(id) = incoming.id {
        write_error(out, id, -32600, "initialized is a notification")
    } else {
        Ok(())
    }
}

fn dispatch_legacy(
    profile: CompilerProfile,
    out: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: Phase,
    service: &mut Service,
) -> std::io::Result<()> {
    if incoming.method == "ping" {
        return reply_legacy(out, incoming.id, json!({}));
    }
    if phase != Phase::Ready {
        return match incoming.id {
            Some(id) => write_error(out, id, -32002, "server is not initialized"),
            None => Ok(()),
        };
    }
    match incoming.method {
        "tools/list" => {
            if incoming
                .params
                .is_some_and(|params| params.contains_key("cursor"))
            {
                if let Some(id) = incoming.id {
                    write_error(out, id, -32602, "the tool list has no continuation cursor")
                } else {
                    Ok(())
                }
            } else {
                reply_legacy(out, incoming.id, json!({ "tools": tools(false) }))
            }
        }
        "tools/call" => dispatch_legacy_tool_call(profile, out, incoming, service),
        _ => match incoming.id {
            Some(id) => write_error(out, id, -32601, format!("no method `{}`", incoming.method)),
            None => Ok(()),
        },
    }
}

fn dispatch_legacy_tool_call(
    profile: CompilerProfile,
    out: &mut dyn Write,
    incoming: Incoming<'_>,
    service: &mut Service,
) -> std::io::Result<()> {
    let Some(id) = incoming.id else {
        return Ok(());
    };
    let Some(params) = incoming.params else {
        return write_error(out, id, -32602, "tools/call needs parameters");
    };
    if params.contains_key("task") {
        return write_error(
            out,
            id,
            -32602,
            "task-augmented tool calls are not supported",
        );
    }
    let (name, arguments) = match tool_invocation(params) {
        Ok(invocation) => invocation,
        Err(message) => return write_error(out, id, -32602, message),
    };
    if !QUERIES.iter().any(|query| query.name == name) {
        return write_error(out, id, -32602, format!("unknown tool `{name}`"));
    }
    let empty_arguments = json!({});
    let request = CompilerRequest::new(profile);
    let outcome = service.call_prepared_with_request(
        &request,
        name,
        arguments.unwrap_or(&empty_arguments),
        &[],
        |value| prepare_legacy_tool_response(&request, &id, value),
    );
    match outcome {
        Ok(payload) => write_line(out, &payload),
        Err(error) => publish_legacy_tool_error(out, &request, &id, error),
    }
}

fn dispatch_modern(
    profile: CompilerProfile,
    out: &mut dyn Write,
    incoming: Incoming<'_>,
    workspaces: &mut Workspaces,
) -> std::io::Result<()> {
    let Some(id) = incoming.id else {
        return Ok(());
    };
    match incoming.method {
        "server/discover" => reply_modern(
            out,
            Some(id),
            json!({
                "supportedVersions": [MODERN_PROTOCOL],
                "capabilities": { "tools": { "listChanged": false } },
                "instructions": "Call `open` to create an explicit workspace, pass its \
                                 `workspace` handle to every program query, and call \
                                 `closeWorkspace` when finished. Up to 32 workspaces may be \
                                 open in one compiler process.",
                "ttlMs": TOOL_LIST_TTL_MS,
                "cacheScope": "public",
            }),
        ),
        "tools/list" => {
            if incoming
                .params
                .is_some_and(|params| params.contains_key("cursor"))
            {
                write_error(out, id, -32602, "the tool list has no continuation cursor")
            } else {
                reply_modern(
                    out,
                    Some(id),
                    json!({
                        "tools": tools(true),
                        "ttlMs": TOOL_LIST_TTL_MS,
                        "cacheScope": "public",
                    }),
                )
            }
        }
        "tools/call" => dispatch_modern_tool_call(profile, out, id, incoming.params, workspaces),
        _ => write_error(out, id, -32601, format!("no method `{}`", incoming.method)),
    }
}

fn dispatch_modern_tool_call(
    profile: CompilerProfile,
    out: &mut dyn Write,
    id: Value,
    params: Option<&serde_json::Map<String, Value>>,
    workspaces: &mut Workspaces,
) -> std::io::Result<()> {
    let Some(params) = params else {
        return write_error(out, id, -32602, "tools/call needs parameters");
    };
    if params.contains_key("task")
        || params.contains_key("requestState")
        || params.contains_key("inputResponses")
    {
        return write_error(
            out,
            id,
            -32602,
            "continued or task-augmented tool calls are not supported",
        );
    }
    let (name, arguments) = match tool_invocation(params) {
        Ok(invocation) => invocation,
        Err(message) => return write_error(out, id, -32602, message),
    };
    if name != CLOSE_WORKSPACE && !QUERIES.iter().any(|query| query.name == name) {
        return write_error(out, id, -32602, format!("unknown tool `{name}`"));
    }
    let empty_arguments = json!({});
    let request = CompilerRequest::new(profile);
    let outcome = workspaces.call_prepared_with_request(
        &request,
        name,
        arguments.unwrap_or(&empty_arguments),
        |value| prepare_modern_tool_response(&request, &id, value),
    );
    match outcome {
        Ok(payload) => write_line(out, &payload),
        Err(error) => publish_modern_tool_error(out, &request, &id, error),
    }
}

fn tool_invocation(
    params: &serde_json::Map<String, Value>,
) -> Result<(&str, Option<&Value>), &'static str> {
    let name = params
        .get("name")
        .and_then(Value::as_str)
        .ok_or("tools/call needs a string `name`")?;
    let arguments = match params.get("arguments") {
        Some(arguments @ Value::Object(_)) => Some(arguments),
        Some(_) => return Err("tool arguments must be an object"),
        None => None,
    };
    Ok((name, arguments))
}

fn is_modern_attempt(incoming: &Incoming<'_>) -> bool {
    if incoming.method == "server/discover" {
        return true;
    }
    let Some(meta) = incoming.params.and_then(|params| params.get("_meta")) else {
        return false;
    };
    let Some(meta) = meta.as_object() else {
        return true;
    };
    [
        "io.modelcontextprotocol/protocolVersion",
        "io.modelcontextprotocol/clientCapabilities",
        "io.modelcontextprotocol/clientInfo",
        "io.modelcontextprotocol/logLevel",
    ]
    .iter()
    .any(|name| meta.contains_key(*name))
}

fn has_modern_protocol_field(incoming: &Incoming<'_>) -> bool {
    incoming
        .params
        .and_then(|params| params.get("_meta"))
        .and_then(Value::as_object)
        .is_some_and(|meta| meta.contains_key("io.modelcontextprotocol/protocolVersion"))
}

fn validate_modern_metadata(
    params: Option<&serde_json::Map<String, Value>>,
) -> Result<(), ModernMetadataError> {
    let meta = params
        .and_then(|params| params.get("_meta"))
        .and_then(Value::as_object)
        .ok_or(ModernMetadataError::Invalid(
            "modern requests need object `params._meta`",
        ))?;
    if !meta.keys().all(|key| valid_meta_key(key)) {
        return Err(ModernMetadataError::Invalid(
            "request metadata contains an invalid key",
        ));
    }
    let version = meta
        .get("io.modelcontextprotocol/protocolVersion")
        .and_then(Value::as_str)
        .ok_or(ModernMetadataError::Invalid(
            "modern requests need a string protocol version in `_meta`",
        ))?;
    if version != MODERN_PROTOCOL {
        return Err(ModernMetadataError::Unsupported(version.to_string()));
    }
    let capabilities = meta
        .get("io.modelcontextprotocol/clientCapabilities")
        .ok_or(ModernMetadataError::Invalid(
            "modern requests need client capabilities in `_meta`",
        ))?;
    if !valid_client_capabilities(capabilities) {
        return Err(ModernMetadataError::Invalid(
            "client capabilities in `_meta` have an invalid shape",
        ));
    }
    if meta
        .get("io.modelcontextprotocol/clientInfo")
        .is_some_and(|info| !valid_implementation(info))
    {
        return Err(ModernMetadataError::Invalid(
            "client info in `_meta` needs valid string `name` and `version` fields",
        ));
    }
    if meta
        .get("io.modelcontextprotocol/logLevel")
        .is_some_and(|level| !valid_log_level(level))
    {
        return Err(ModernMetadataError::Invalid(
            "the request log level is invalid",
        ));
    }
    if meta
        .get("progressToken")
        .is_some_and(|token| !valid_id(token))
    {
        return Err(ModernMetadataError::Invalid(
            "the progress token must be a string or integer",
        ));
    }
    Ok(())
}

fn valid_client_capabilities(value: &Value) -> bool {
    let Some(capabilities) = value.as_object() else {
        return false;
    };
    for name in [
        "roots",
        "sampling",
        "elicitation",
        "experimental",
        "extensions",
    ] {
        if capabilities
            .get(name)
            .is_some_and(|value| !value.is_object())
        {
            return false;
        }
    }
    if let Some(sampling) = capabilities.get("sampling").and_then(Value::as_object)
        && ["context", "tools"]
            .iter()
            .any(|name| sampling.get(*name).is_some_and(|value| !value.is_object()))
    {
        return false;
    }
    if let Some(elicitation) = capabilities.get("elicitation").and_then(Value::as_object)
        && ["form", "url"].iter().any(|name| {
            elicitation
                .get(*name)
                .is_some_and(|value| !value.is_object())
        })
    {
        return false;
    }
    if let Some(experimental) = capabilities.get("experimental").and_then(Value::as_object)
        && experimental.values().any(|value| !value.is_object())
    {
        return false;
    }
    if let Some(extensions) = capabilities.get("extensions").and_then(Value::as_object)
        && extensions
            .iter()
            .any(|(name, value)| !name.contains('/') || !valid_meta_key(name) || !value.is_object())
    {
        return false;
    }
    true
}

fn valid_implementation(value: &Value) -> bool {
    let Some(info) = value.as_object() else {
        return false;
    };
    if !info.get("name").is_some_and(Value::is_string)
        || !info.get("version").is_some_and(Value::is_string)
        || ["title", "description", "websiteUrl"]
            .iter()
            .any(|name| info.get(*name).is_some_and(|value| !value.is_string()))
    {
        return false;
    }
    let Some(icons) = info.get("icons") else {
        return true;
    };
    let Some(icons) = icons.as_array() else {
        return false;
    };
    icons.iter().all(valid_icon)
}

fn valid_icon(value: &Value) -> bool {
    let Some(icon) = value.as_object() else {
        return false;
    };
    if !icon.get("src").is_some_and(Value::is_string)
        || icon.get("mimeType").is_some_and(|value| !value.is_string())
        || icon
            .get("theme")
            .is_some_and(|value| !matches!(value.as_str(), Some("light" | "dark")))
    {
        return false;
    }
    icon.get("sizes").is_none_or(|sizes| {
        sizes
            .as_array()
            .is_some_and(|sizes| sizes.iter().all(Value::is_string))
    })
}

fn valid_log_level(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some(
            "debug" | "info" | "notice" | "warning" | "error" | "critical" | "alert" | "emergency"
        )
    )
}

fn valid_meta_key(key: &str) -> bool {
    let Some((prefix, name)) = key.split_once('/') else {
        return valid_meta_name(key);
    };
    if prefix.is_empty() || name.contains('/') || !prefix.split('.').all(valid_meta_label) {
        return false;
    }
    valid_meta_name(name)
}

fn valid_meta_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
}

fn valid_meta_name(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let bytes = name.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphanumeric)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(*byte, b'-' | b'_' | b'.'))
}

impl Workspaces {
    fn confined(root: &Path) -> std::io::Result<Workspaces> {
        let root = wizc::project::ConfinedSourceRoot::open(root).map_err(|error| {
            std::io::Error::other(format!("cannot confine to `{}`: {error}", root.display()))
        })?;
        Ok(Workspaces {
            open: Vec::new(),
            root: Arc::new(root),
        })
    }

    /// One compiler service, confined the way this server is. A root that has
    /// stopped existing is a refusal here, not a silent widening.
    fn service(&self) -> Service {
        Service::within(Arc::clone(&self.root))
    }

    #[cfg(test)]
    fn call(&mut self, name: &str, arguments: &Value) -> Result<Value, QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let answer = self
            .call_prepared_with_request(&request, name, arguments, |answer| Ok(answer.to_value()));
        crate::queries::publish_prepared_query(&request, answer)
    }

    fn call_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        name: &str,
        arguments: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        match name {
            "open" => self.open(request, arguments, prepare),
            CLOSE_WORKSPACE => self.close(request, arguments, prepare),
            "explain" | "explained" => {
                Service::new().call_prepared_with_request(request, name, arguments, &[], prepare)
            }
            _ => self.in_workspace(request, name, arguments, prepare),
        }
    }

    #[cfg(test)]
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

    fn open<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        arguments: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.open_with_handle_source(
            request,
            arguments,
            |bytes| {
                getrandom::fill(bytes).map_err(|error| {
                    request_error(
                        request,
                        format_args!("cannot create a workspace handle: {error}"),
                    )
                })
            },
            prepare,
        )
    }

    fn open_with_handle_source<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        arguments: &Value,
        mut fill_handle: impl FnMut(&mut [u8; 16]) -> Result<(), QueryError>,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.work(1)?;
        if self.open.len() >= MAX_WORKSPACES {
            return Err(request_error(
                request,
                format_args!(
                    "at most {MAX_WORKSPACES} workspaces may be open; call `{CLOSE_WORKSPACE}`"
                ),
            ));
        }
        request.work(1)?;
        let mut service = Service::within_with_request(request, &self.root)?;
        service.retirement_work_with_request(request)?;
        let handle = self.fresh_handle(request, &mut fill_handle)?;
        let moved_work = u64::try_from(self.open.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        request.work(add_work(request, moved_work, 2)?)?;
        let mut next_open = Vec::new();
        let mut capacity = 0;
        let required =
            self.open.len().checked_add(1).ok_or_else(|| {
                request.fail(wizc::compiler_control::CompilerError::AllocationFailed)
            })?;
        request.reserve_vec(&mut next_open, &mut capacity, required)?;
        request.work(1)?;
        let response =
            service.call_prepared_with_request(request, "open", arguments, &[], |result| {
                let QueryAnswer::Files {
                    files,
                    workspace: None,
                } = result
                else {
                    return Err(request_error(
                        request,
                        format_args!("the compiler returned an invalid open result"),
                    ));
                };
                let mut copied = Vec::new();
                let mut copied_capacity = 0;
                for file in files {
                    if copied.is_empty() {
                        crate::compiler::admit_scalar_collection_owner(request)?;
                    }
                    crate::compiler::admit_scalar_owner(request)?;
                    let file = request.copy_temporary_text(file)?;
                    request.push_vec(&mut copied, &mut copied_capacity, file)?;
                }
                crate::queries::prepare_query_answer(
                    request,
                    QueryAnswer::Files {
                        files: copied,
                        workspace: Some(request.copy_temporary_text(&handle)?),
                    },
                    prepare,
                )
            })?;
        next_open.append(&mut self.open);
        next_open.push(Workspace { handle, service });
        self.open = next_open;
        Ok(response)
    }

    fn close<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        arguments: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.work(1)?;
        let arguments = arguments.as_object().ok_or_else(|| {
            request_error(
                request,
                format_args!("`closeWorkspace` parameters must be an object"),
            )
        })?;
        if arguments.len() != 1 {
            return Err(request_error(
                request,
                format_args!("`closeWorkspace` accepts only `workspace`"),
            ));
        }
        request.lookup(9)?;
        let handle = arguments
            .get("workspace")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("`closeWorkspace` needs a string `workspace`"),
                )
            })?;
        let handle_len = u64::try_from(handle.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        let mut found = None;
        for (index, workspace) in self.open.iter().enumerate() {
            request.work(1)?;
            request.lookup(handle_len)?;
            if workspace.handle == handle {
                found = Some(index);
                break;
            }
        }
        let index = found.ok_or_else(|| {
            request_error(
                request,
                format_args!("unknown or closed workspace `{handle}`"),
            )
        })?;
        let shifted = u64::try_from(self.open.len() - index)
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        let retirement = workspace_retirement_work(request, &self.open[index])?;
        request.work(add_work(request, shifted, retirement)?)?;
        let response = crate::queries::prepare_query_answer(request, QueryAnswer::Closed, prepare)?;
        request.try_publish()?;
        self.open.remove(index);
        Ok(response)
    }

    fn in_workspace<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        name: &str,
        arguments: &Value,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.work(1)?;
        let object = arguments.as_object().ok_or_else(|| {
            request_error(
                request,
                format_args!("`{name}` parameters must be an object"),
            )
        })?;
        request.lookup(9)?;
        let handle = object
            .get("workspace")
            .and_then(Value::as_str)
            .ok_or_else(|| {
                request_error(request, format_args!("`{name}` needs a string `workspace`"))
            })?;
        let handle_len = u64::try_from(handle.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?;
        let mut found = None;
        for (index, workspace) in self.open.iter().enumerate() {
            request.work(1)?;
            request.lookup(handle_len)?;
            if workspace.handle == handle {
                found = Some(index);
                break;
            }
        }
        let index = found.ok_or_else(|| {
            request_error(
                request,
                format_args!("unknown or closed workspace `{handle}`"),
            )
        })?;
        let workspace = &mut self.open[index];
        workspace.service.call_prepared_with_request(
            request,
            name,
            arguments,
            &["workspace"],
            prepare,
        )
    }

    fn fresh_handle(
        &self,
        request: &CompilerRequest,
        mut fill: impl FnMut(&mut [u8; 16]) -> Result<(), QueryError>,
    ) -> Result<String, QueryError> {
        for _ in 0..4 {
            let candidate_retirement = handle_retirement_work(request)?;
            request.work(candidate_retirement)?;
            request.work(1)?;
            let mut bytes = [0_u8; 16];
            fill(&mut bytes)?;
            let handle = encode_handle(request, bytes)?;
            let mut unique = true;
            for workspace in &self.open {
                request.work(1)?;
                request.lookup(35)?;
                if workspace.handle == handle {
                    unique = false;
                    break;
                }
            }
            if unique {
                return Ok(handle);
            }
        }
        Err(request_error(
            request,
            format_args!("cannot create a unique workspace handle"),
        ))
    }
}

fn encode_handle(request: &CompilerRequest, bytes: [u8; 16]) -> Result<String, CompilerError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    request.work(3)?;
    let mut encoded = [b'0'; 35];
    encoded[..3].copy_from_slice(b"ws_");
    for (index, byte) in bytes.into_iter().enumerate() {
        request.work(1)?;
        encoded[3 + index * 2] = HEX[usize::from(byte >> 4)];
        encoded[4 + index * 2] = HEX[usize::from(byte & 0x0f)];
    }
    request.work(35)?;
    let encoded =
        std::str::from_utf8(&encoded).map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    request.copy_text(encoded)
}

fn server_info() -> Value {
    json!({
        "name": "wzi",
        "title": "Wizzy compiler",
        "version": env!("CARGO_PKG_VERSION"),
    })
}

fn parse_incoming(message: &Value) -> Result<Incoming<'_>, &'static str> {
    let object = message
        .as_object()
        .ok_or("an MCP message must be an object")?;
    if object.get("jsonrpc").and_then(Value::as_str) != Some("2.0") {
        return Err("an MCP message must say `jsonrpc: 2.0`");
    }
    let method = object
        .get("method")
        .and_then(Value::as_str)
        .ok_or("an MCP request or notification needs a string `method`")?;
    let id = match object.get("id") {
        Some(id) if valid_id(id) => Some(id.clone()),
        Some(_) => return Err("an MCP request ID must be a string or integer"),
        None => None,
    };
    let params = match object.get("params") {
        Some(Value::Object(params)) => Some(params),
        Some(_) => return Err("MCP method parameters must be an object"),
        None => None,
    };
    Ok(Incoming { id, method, params })
}

fn readable_id(message: &Value) -> Option<&Value> {
    message.as_object()?.get("id").filter(|id| valid_id(id))
}

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()
}

fn initialize_version(
    params: Option<&serde_json::Map<String, Value>>,
) -> Result<&str, &'static str> {
    let params = params.ok_or("initialize needs parameters")?;
    let version = params
        .get("protocolVersion")
        .and_then(Value::as_str)
        .ok_or("initialize needs a string `protocolVersion`")?;
    if !params.get("capabilities").is_some_and(Value::is_object) {
        return Err("initialize needs object `capabilities`");
    }
    let client = params
        .get("clientInfo")
        .and_then(Value::as_object)
        .ok_or("initialize needs object `clientInfo`")?;
    if !client.get("name").is_some_and(Value::is_string)
        || !client.get("version").is_some_and(Value::is_string)
    {
        return Err("initialize `clientInfo` needs string `name` and `version`");
    }
    Ok(version)
}

/// The tool list, generated from the query table so the two cannot disagree.
fn tools(modern: bool) -> Vec<Value> {
    let mut tools: Vec<Value> = QUERIES
        .iter()
        .map(|query| {
            let mut description = query.summary.to_string();
            if modern && query_needs_workspace(query) {
                description.push_str(" Pass the `workspace` returned by `open`.");
            } else if !modern && query_needs_workspace(query) {
                description.push_str(" Call `open` first.");
            }
            if query.name == "open" {
                description.push_str(" Give exactly one of `file` or `root`.");
                if modern {
                    description.push_str(
                        " It returns a process-local handle valid until `closeWorkspace` or exit.",
                    );
                }
            }
            json!({
                "name": query.name,
                "description": description,
                "inputSchema": input_schema(query, modern),
            })
        })
        .collect();
    if modern {
        tools.push(json!({
            "name": CLOSE_WORKSPACE,
            "description": "Release a workspace handle and its compiler state.",
            "inputSchema": {
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "properties": {
                    "workspace": {
                        "type": "string",
                        "description": "the handle returned by `open`",
                    },
                },
                "required": ["workspace"],
                "additionalProperties": false,
            },
        }));
    }
    tools
}

fn query_needs_workspace(query: &Query) -> bool {
    !matches!(query.name, "open" | "explain" | "explained")
}

fn input_schema(query: &Query, modern: bool) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    let mut exclusive: Vec<(&str, Vec<&str>)> = Vec::new();
    for param in query.params {
        let schema = match param.kind {
            ParamType::String => json!({
                "type": "string",
                "description": param.about,
            }),
            ParamType::Position => json!({
                "type": "integer",
                "minimum": 0,
                "description": param.about,
            }),
        };
        properties.insert(param.name.to_string(), schema);
        match param.rule {
            ParamRule::Required => required.push(param.name),
            ParamRule::ExactlyOne(group) => {
                if let Some((_, members)) = exclusive.iter_mut().find(|(name, _)| *name == group) {
                    members.push(param.name);
                } else {
                    exclusive.push((group, vec![param.name]));
                }
            }
        }
    }
    if modern && query_needs_workspace(query) {
        properties.insert(
            "workspace".to_string(),
            json!({
                "type": "string",
                "description": "the handle returned by `open`",
            }),
        );
        required.push("workspace");
    }
    let mut schema = json!({
        "$schema": "https://json-schema.org/draft/2020-12/schema",
        "type": "object",
        "properties": properties,
        "required": required,
        "additionalProperties": false,
    });
    if !exclusive.is_empty() {
        let groups = exclusive
            .into_iter()
            .map(|(_, members)| {
                let alternatives = members
                    .into_iter()
                    .map(|name| json!({ "required": [name] }))
                    .collect::<Vec<_>>();
                json!({ "oneOf": alternatives })
            })
            .collect::<Vec<_>>();
        schema["allOf"] = Value::Array(groups);
    }
    schema
}

fn tool_error(error: QueryError) -> Value {
    json!({
        "content": [{ "type": "text", "text": error.to_string() }],
        "structuredContent": { "error": error },
        "isError": true,
    })
}

fn publish_legacy_tool_error(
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

fn publish_modern_tool_error(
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

fn prepare_legacy_tool_response<T: Serialize + ?Sized>(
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

fn prepare_modern_tool_response<T: Serialize + ?Sized>(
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

#[derive(Serialize)]
struct LegacyToolReply<'a, T: ?Sized> {
    id: &'a Value,
    jsonrpc: &'static str,
    result: ToolResult<'a, T>,
}

#[derive(Serialize)]
struct ModernToolReply<'a, T: ?Sized> {
    id: &'a Value,
    jsonrpc: &'static str,
    result: ModernToolResult<'a, T>,
}

#[derive(Serialize)]
struct LegacyToolFailureReply<'a> {
    id: &'a Value,
    jsonrpc: &'static str,
    result: ToolFailureResult<'a>,
}

#[derive(Serialize)]
struct ModernToolFailureReply<'a> {
    id: &'a Value,
    jsonrpc: &'static str,
    result: ModernToolFailureResult<'a>,
}

#[derive(Serialize)]
struct ToolResult<'a, T: ?Sized> {
    content: [ToolContent<'a, T>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "structuredContent")]
    structured_content: &'a T,
}

#[derive(Serialize)]
struct ModernToolResult<'a, T: ?Sized> {
    #[serde(rename = "_meta")]
    meta: ToolMetadata,
    content: [ToolContent<'a, T>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "resultType")]
    result_type: &'static str,
    #[serde(rename = "structuredContent")]
    structured_content: &'a T,
}

#[derive(Serialize)]
struct ToolFailureResult<'a> {
    content: [ToolFailureContent<'a>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "structuredContent")]
    structured_content: StructuredToolError<'a>,
}

#[derive(Serialize)]
struct ModernToolFailureResult<'a> {
    #[serde(rename = "_meta")]
    meta: ToolMetadata,
    content: [ToolFailureContent<'a>; 1],
    #[serde(rename = "isError")]
    is_error: bool,
    #[serde(rename = "resultType")]
    result_type: &'static str,
    #[serde(rename = "structuredContent")]
    structured_content: StructuredToolError<'a>,
}

#[derive(Serialize)]
struct ToolFailureContent<'a> {
    text: DisplayError<'a>,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct StructuredToolError<'a> {
    error: &'a QueryError,
}

struct DisplayError<'a>(&'a QueryError);

impl Serialize for DisplayError<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self.0)
    }
}

#[derive(Serialize)]
struct ToolContent<'a, T: ?Sized> {
    text: PrettyJson<'a, T>,
    #[serde(rename = "type")]
    kind: &'static str,
}

#[derive(Serialize)]
struct ToolMetadata {
    #[serde(rename = "io.modelcontextprotocol/serverInfo")]
    server_info: ToolServerInfo,
}

#[derive(Serialize)]
struct ToolServerInfo {
    name: &'static str,
    title: &'static str,
    version: &'static str,
}

struct PrettyJson<'a, T: ?Sized>(&'a T);

impl<T: Serialize + ?Sized> Serialize for PrettyJson<'_, T> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<T: Serialize + ?Sized> std::fmt::Display for PrettyJson<'_, T> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let mut writer = Utf8FormatWriter::new(formatter);
        let result = self
            .0
            .serialize(&mut serde_json::Serializer::pretty(&mut writer))
            .map_err(|_| std::fmt::Error);
        result.and_then(|()| writer.finish())
    }
}

struct Utf8FormatWriter<'a, W: ?Sized> {
    output: &'a mut W,
    pending: [u8; 4],
    pending_len: usize,
}

impl<'a, W: ?Sized> Utf8FormatWriter<'a, W> {
    fn new(output: &'a mut W) -> Self {
        Self {
            output,
            pending: [0; 4],
            pending_len: 0,
        }
    }

    fn finish(&self) -> std::fmt::Result {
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

fn reply_legacy(out: &mut dyn Write, id: Option<Value>, result: Value) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn reply_modern(out: &mut dyn Write, id: Option<Value>, result: Value) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(out, &modern_payload(&id, result)?)
}

fn modern_payload(id: &Value, mut result: Value) -> std::io::Result<Value> {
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

fn write_line<T: std::fmt::Display + ?Sized>(
    out: &mut dyn Write,
    payload: &T,
) -> std::io::Result<()> {
    writeln!(out, "{payload}")?;
    out.flush()
}

fn write_error(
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

fn write_error_data(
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

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::{Value, json};

    use crate::serve::tests::{PROGRAM, scratch};

    #[test]
    fn legacy_answer_bytes_include_the_envelope_and_text_twin() {
        use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

        const EXPECTED: &str = r#"{"id":7,"jsonrpc":"2.0","result":{"content":[{"text":"null","type":"text"}],"isError":false,"structuredContent":null}}"#;
        for bytes in [EXPECTED.len(), EXPECTED.len() - 1] {
            let limits = CompilerLimits {
                answer_bytes: bytes as u64,
                ..CompilerLimits::default()
            };
            let request = CompilerRequest::new(limits.validate().unwrap());
            let result = super::prepare_legacy_tool_response(&request, &json!(7), &Value::Null);
            if bytes == EXPECTED.len() {
                assert_eq!(result.unwrap(), EXPECTED);
                request.try_publish().unwrap();
            } else {
                let error = CompilerError::BudgetExceeded {
                    accounting_version: 1,
                    limits,
                };
                assert_eq!(result, Err(super::QueryError::Compiler(error.clone())));
                assert_eq!(request.try_publish(), Err(error));
            }
        }
    }

    #[test]
    fn a_zero_answer_limit_refuses_before_emitting_either_result_twin() {
        use wizc::compiler_control::{
            CompilerError, CompilerLimits, CompilerRequest, CompilerUsage,
        };

        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let value = json!([1, 2, 3]);
        let failure = super::prepare_legacy_tool_response(&request, &json!(7), &value)
            .expect_err("a zero-byte answer limit must refuse the response");
        assert!(matches!(
            failure,
            super::QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert_eq!(request.usage(), CompilerUsage::default());
        let super::QueryError::Compiler(error) = failure else {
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
            .open_buffer(FILE, "fn main() { missing }\n".into())
            .unwrap();
        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let received_sarif = Cell::new(false);
        let result =
            service.call_prepared_with_request(&request, "sarif", &json!({}), &[], |answer| {
                received_sarif.set(matches!(answer, QueryAnswer::Sarif(_)));
                super::prepare_legacy_tool_response(&request, &json!(7), answer)
            });
        let error = CompilerError::BudgetExceeded {
            accounting_version: 1,
            limits,
        };
        assert!(received_sarif.get(), "SARIF stayed a serializable report");
        assert_eq!(result, Err(super::QueryError::Compiler(error.clone())));
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn the_text_twin_keeps_the_existing_pretty_json_spelling() {
        use wizc::compiler_control::{CompilerProfile, CompilerRequest};

        let value = json!({ "light": "Ã©", "numbers": [1, 2] });
        let request = CompilerRequest::new(CompilerProfile::default());
        let body = super::prepare_legacy_tool_response(&request, &json!(7), &value).unwrap();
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
        let mut writer = super::Utf8FormatWriter::new(&mut output);
        writer.write_all(&[0xf0, 0x9f]).unwrap();
        writer.write_all(&[0x92]).unwrap();
        writer.write_all(&[0xa1]).unwrap();
        writer.finish().unwrap();
        assert_eq!(output, char::from_u32(0x1f4a1).unwrap().to_string());

        let mut output = String::new();
        let mut writer = super::Utf8FormatWriter::new(&mut output);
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
        let expected = super::modern_payload(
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
            let prepared = super::prepare_modern_tool_response(&request, &id, &value);
            if bytes == expected.len() {
                let body = prepared.unwrap();
                assert_eq!(body, expected);
                request.try_publish().unwrap();
            } else {
                let error = prepared.unwrap_err();
                let super::QueryError::Compiler(error) = error else {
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
            let handle = super::encode_handle(&request, bytes).unwrap();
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
        use wizc::compiler_control::{
            CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
        };

        let seeded = || {
            let mut workspaces =
                super::Workspaces::confined(&std::env::temp_dir()).expect("confined workspaces");
            workspaces.open.push(super::Workspace {
                handle: format!("ws_{}", "11".repeat(16)),
                service: crate::queries::Service::new(),
            });
            workspaces
        };
        let generate = |workspaces: &super::Workspaces, request: &CompilerRequest| {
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
                super::QueryError::Compiler(CompilerError::BudgetExceeded { .. })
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
            let super::QueryError::Compiler(error) = failure else {
                panic!("the one-under handle must stop at the compiler boundary")
            };
            assert_eq!(request.try_publish(), Err(error));
        }
    }

    #[test]
    fn cancellation_after_a_handle_collision_preserves_the_workspace_registry() {
        use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

        let mut workspaces =
            super::Workspaces::confined(&std::env::temp_dir()).expect("confined workspaces");
        workspaces.open.push(super::Workspace {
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
                    request.poll().map_err(super::QueryError::from)
                }
            })
            .expect_err("cancellation must stop generation after the collision");
        assert_eq!(
            failure,
            super::QueryError::Compiler(CompilerError::Cancelled)
        );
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
            super::Workspaces::confined(std::path::Path::new(&file).parent().unwrap()).unwrap();
        let capacity = workspaces.open.capacity();
        let limit = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        }
        .validate()
        .unwrap();
        let request = CompilerRequest::new(limit);
        let refused = workspaces.call_prepared_with_request(
            &request,
            "open",
            &json!({"file": file}),
            |value| super::prepare_modern_tool_response(&request, &json!(1), &value),
        );
        assert!(matches!(
            &refused,
            Err(super::QueryError::Compiler(
                wizc::compiler_control::CompilerError::BudgetExceeded { .. }
            ))
        ));
        assert!(workspaces.open.is_empty());
        assert_eq!(workspaces.open.capacity(), capacity);
        let super::QueryError::Compiler(error) = refused.unwrap_err() else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));

        let opened = workspaces.call("open", &json!({"file": file})).unwrap();
        let handle = opened["workspace"].clone();
        let request = CompilerRequest::new(limit);
        let failure = workspaces
            .call_prepared_with_request(
                &request,
                super::CLOSE_WORKSPACE,
                &json!({"workspace": handle}),
                |value| super::prepare_modern_tool_response(&request, &json!(2), &value),
            )
            .expect_err("a zero-byte answer limit must refuse the close");
        assert!(matches!(
            failure,
            super::QueryError::Compiler(
                wizc::compiler_control::CompilerError::BudgetExceeded { .. }
            )
        ));
        assert_eq!(workspaces.open.len(), 1);
        let super::QueryError::Compiler(error) = failure else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));

        let request = CompilerRequest::new(CompilerProfile::default());
        workspaces
            .call_prepared_with_request(
                &request,
                super::CLOSE_WORKSPACE,
                &json!({"workspace": handle}),
                |value| super::prepare_modern_tool_response(&request, &json!(3), &value),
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
        let run = |workspaces: &mut super::Workspaces, request: &CompilerRequest| {
            workspaces.call_prepared_with_handle_source(
                request,
                "open",
                &arguments,
                |bytes| {
                    *bytes = [0x5a; 16];
                    Ok(())
                },
                |value| super::prepare_modern_tool_response(request, &json!(7), &value),
            )
        };

        let mut baseline = super::Workspaces::confined(root).unwrap();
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
        let mut exact = super::Workspaces::confined(root).unwrap();
        let request = CompilerRequest::new(profile(usage.work, usage.storage));
        run(&mut exact, &request).unwrap();
        assert_eq!(request.usage(), usage);
        assert_eq!(exact.open.len(), 1);

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let mut workspaces = super::Workspaces::confined(root).unwrap();
            let capacity = workspaces.open.capacity();
            let request = CompilerRequest::new(profile(work, storage));
            let failure = run(&mut workspaces, &request).expect_err("open must be refused");
            assert!(matches!(
                failure,
                super::QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert!(workspaces.open.is_empty());
            assert_eq!(workspaces.open.capacity(), capacity);
            assert_eq!(
                run(&mut workspaces, &request).expect_err("failure must be sticky"),
                failure
            );
            let super::QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let mut cancelled = super::Workspaces::confined(root).unwrap();
        let capacity = cancelled.open.capacity();
        let request = CompilerRequest::new(profile(usage.work, usage.storage));
        assert!(request.cancel_handle().cancel());
        assert!(matches!(
            run(&mut cancelled, &request),
            Err(super::QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert!(cancelled.open.is_empty());
        assert_eq!(cancelled.open.capacity(), capacity);
        assert_eq!(request.usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

        let mut cancelled = super::Workspaces::confined(root).unwrap();
        let capacity = cancelled.open.capacity();
        let request = CompilerRequest::new(CompilerProfile::default());
        let failure = cancelled
            .call_prepared_with_handle_source(
                &request,
                "open",
                &arguments,
                |bytes| {
                    *bytes = [0x5a; 16];
                    Ok(())
                },
                |value| {
                    assert!(request.cancel_handle().cancel());
                    super::prepare_modern_tool_response(&request, &json!(7), &value)
                },
            )
            .expect_err("publication-time cancellation must refuse the open");
        assert!(matches!(
            failure,
            super::QueryError::Compiler(CompilerError::Cancelled)
        ));
        assert!(cancelled.open.is_empty());
        assert_eq!(cancelled.open.capacity(), capacity);
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn modern_workspace_open_moves_existing_workspaces_at_an_exact_boundary() {
        use wizc::compiler_control::{
            CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
        };

        let file = scratch("modern_nonempty_open_boundary.wzi", "fn main() {}\n");
        let root = std::path::Path::new(&file).parent().unwrap();
        let arguments = json!({ "file": file });
        let seeded = || {
            let mut workspaces = super::Workspaces::confined(root).unwrap();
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
                    |value| super::prepare_modern_tool_response(&request, &json!(6), &value),
                )
                .unwrap();
            assert_eq!(workspaces.open.len(), 1);
            workspaces
        };
        let run = |workspaces: &mut super::Workspaces, request: &CompilerRequest| {
            workspaces.call_prepared_with_handle_source(
                request,
                "open",
                &arguments,
                |bytes| {
                    *bytes = [0x5a; 16];
                    Ok(())
                },
                |value| super::prepare_modern_tool_response(request, &json!(7), &value),
            )
        };

        let mut empty = super::Workspaces::confined(root).unwrap();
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
                super::QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(workspaces.open.len(), 1);
            assert_eq!(workspaces.open[0].handle, existing_handle);
            assert_eq!(workspaces.open.capacity(), capacity);
            assert_eq!(
                run(&mut workspaces, &request).expect_err("failure must be sticky"),
                failure
            );
            let super::QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let mut cancelled = seeded();
        let existing_handle = cancelled.open[0].handle.clone();
        let capacity = cancelled.open.capacity();
        let request = CompilerRequest::new(CompilerProfile::default());
        let failure = cancelled
            .call_prepared_with_handle_source(
                &request,
                "open",
                &arguments,
                |bytes| {
                    *bytes = [0x5a; 16];
                    Ok(())
                },
                |value| {
                    assert!(request.cancel_handle().cancel());
                    super::prepare_modern_tool_response(&request, &json!(7), &value)
                },
            )
            .expect_err("publication-time cancellation must refuse the open");
        assert!(matches!(
            failure,
            super::QueryError::Compiler(CompilerError::Cancelled)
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
            let mut workspaces = super::Workspaces::confined(root).unwrap();
            let answer = workspaces.call("open", &json!({ "file": file })).unwrap();
            let handle = answer["workspace"].as_str().unwrap().to_string();
            (workspaces, handle)
        };
        let run = |workspaces: &mut super::Workspaces, handle: &str, request: &CompilerRequest| {
            workspaces.call_prepared_with_request(
                request,
                super::CLOSE_WORKSPACE,
                &json!({ "workspace": handle }),
                |value| super::prepare_modern_tool_response(request, &json!(7), &value),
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
            let failure =
                run(&mut workspaces, &handle, &request).expect_err("close must be refused");
            assert!(matches!(
                failure,
                super::QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(workspaces.open.len(), 1);
            assert_eq!(workspaces.open[0].handle, handle);
            assert_eq!(
                run(&mut workspaces, &handle, &request).expect_err("failure must be sticky"),
                failure
            );
            let super::QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let (mut cancelled, handle) = opened();
        let request = CompilerRequest::new(profile(usage.work, usage.storage));
        assert!(request.cancel_handle().cancel());
        assert!(matches!(
            run(&mut cancelled, &handle, &request),
            Err(super::QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.open.len(), 1);
        assert_eq!(cancelled.open[0].handle, handle);
        assert_eq!(request.usage(), CompilerUsage::default());
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    fn talk(messages: &[Value]) -> Vec<Value> {
        let mut input = String::new();
        for message in messages {
            input.push_str(&message.to_string());
            input.push('\n');
        }
        let mut out = Vec::new();
        super::run(
            &std::env::temp_dir(),
            &mut Cursor::new(input.into_bytes()),
            &mut out,
        )
        .expect("the server runs");
        String::from_utf8(out)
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
                    "io.modelcontextprotocol/protocolVersion": super::MODERN_PROTOCOL,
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

    #[test]
    fn the_tool_list_is_the_query_table() {
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ]);
        assert_eq!(
            out[0]["result"]["protocolVersion"],
            json!(super::LEGACY_PROTOCOL)
        );
        let instructions = out[0]["result"]["instructions"]
            .as_str()
            .expect("server instructions");
        assert!(instructions.contains("project `root`"), "{instructions}");
        assert!(instructions.contains("semantic rename"), "{instructions}");
        let tools = out[1]["result"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), crate::queries::QUERIES.len());
        let open = tools
            .iter()
            .find(|t| t["name"] == json!("open"))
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
            .find(|t| t["name"] == json!("typeAt"))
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
        let out = talk(&[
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

        let discovery = &out[0]["result"];
        assert_eq!(
            discovery["supportedVersions"],
            json!([super::MODERN_PROTOCOL])
        );
        assert_eq!(discovery["resultType"], json!("complete"));
        assert_eq!(discovery["cacheScope"], json!("public"));
        assert_eq!(discovery["ttlMs"], json!(super::TOOL_LIST_TTL_MS));
        assert_eq!(
            discovery["_meta"]["io.modelcontextprotocol/serverInfo"]["name"],
            json!("wzi")
        );

        let listing = &out[1]["result"];
        assert_eq!(listing["resultType"], json!("complete"));
        assert_eq!(listing["cacheScope"], json!("public"));
        assert_eq!(listing["ttlMs"], json!(super::TOOL_LIST_TTL_MS));
        assert_eq!(listing["tools"], out[2]["result"]["tools"]);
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
            .find(|tool| tool["name"] == json!(super::CLOSE_WORKSPACE))
            .expect("closeWorkspace");
        assert_eq!(close["inputSchema"]["additionalProperties"], json!(false));

        assert_eq!(out[3]["error"]["code"], json!(-32601));
        let opened = &out[4]["result"];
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
        assert_eq!(out[5]["error"]["code"], json!(-32602));
        assert_eq!(out[6]["error"]["code"], json!(-32601));
    }

    #[test]
    fn modern_metadata_is_an_executable_boundary() {
        let mut missing_capabilities = json!({
            "io.modelcontextprotocol/protocolVersion": super::MODERN_PROTOCOL,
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
                    "io.modelcontextprotocol/protocolVersion": super::MODERN_PROTOCOL,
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
                    "io.modelcontextprotocol/protocolVersion": super::MODERN_PROTOCOL,
                    "io.modelcontextprotocol/clientCapabilities": {},
                    "not a key": true,
                },
            },
        });
        let out = talk(&[
            json!({
                "jsonrpc": "2.0", "id": 1, "method": "server/discover", "params": {},
            }),
            missing_capabilities,
            unsupported,
            malformed_client,
            malformed_key,
        ]);
        assert_eq!(out[0]["error"]["code"], json!(-32602));
        assert_eq!(out[1]["error"]["code"], json!(-32602));
        assert_eq!(out[2]["error"]["code"], json!(-32022));
        assert_eq!(
            out[2]["error"]["data"],
            json!({
                "supported": [super::MODERN_PROTOCOL],
                "requested": "1900-01-01",
            })
        );
        assert_eq!(out[3]["error"]["code"], json!(-32602));
        assert_eq!(out[4]["error"]["code"], json!(-32602));
    }

    #[test]
    fn modern_client_identity_is_optional() {
        let out = talk(&[json!({
            "jsonrpc": "2.0",
            "id": 1,
            "method": "tools/list",
            "params": {
                "_meta": {
                    "io.modelcontextprotocol/protocolVersion": super::MODERN_PROTOCOL,
                    "io.modelcontextprotocol/clientCapabilities": {},
                },
            },
        })]);

        assert_eq!(out[0]["result"]["resultType"], json!("complete"));
        assert_eq!(
            out[0]["result"]["tools"]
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
        let mut workspaces = super::Workspaces::confined(&std::env::temp_dir()).unwrap();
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
                .call(
                    super::CLOSE_WORKSPACE,
                    &json!({ "workspace": first_handle }),
                )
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
        let mut workspaces = super::Workspaces::confined(&std::env::temp_dir()).unwrap();
        for index in 0..super::MAX_WORKSPACES {
            workspaces.open.push(super::Workspace {
                handle: format!("occupied-{index}"),
                service: crate::queries::Service::new(),
            });
        }
        let error = workspaces
            .call("open", &json!({ "file": "never-read.wzi" }))
            .expect_err("capacity is enforced before more state is created");
        assert!(
            error
                .to_string()
                .contains(&super::MAX_WORKSPACES.to_string()),
            "{error}"
        );
        assert!(
            error.to_string().contains(super::CLOSE_WORKSPACE),
            "{error}"
        );
    }

    #[test]
    fn callable_queries_keep_both_mcp_twins_across_body_transitions() {
        use crate::serve::tests::{
            CALLABLE_TARGETS, assert_callable_facts, callable_cases, callable_position,
        };
        let file = scratch("mcp-callables.wzi", CALLABLE_TARGETS);
        let cases = callable_cases();
        let mut requests = vec![
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": { "name": "open", "arguments": { "file": file } } }),
        ];
        for (index, (source, _, _)) in cases.iter().enumerate() {
            let (line, column) = callable_position(source, "answer()");
            requests.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 3, "method": "tools/call", "params": { "name": "edit", "arguments": { "file": file, "source": source } } }));
            requests.push(json!({ "jsonrpc": "2.0", "id": index * 2 + 4, "method": "tools/call", "params": { "name": "hover", "arguments": { "file": file, "line": line, "column": column } } }));
        }
        let out = talk(&requests);
        let mut modern = super::Workspaces::confined(&std::env::temp_dir()).unwrap();
        let workspace = modern.call("open", &json!({ "file": file })).unwrap()["workspace"]
            .as_str()
            .unwrap()
            .to_string();
        for (index, (source, inferred, expanded)) in cases.iter().enumerate() {
            let legacy = &out[index * 2 + 3]["result"];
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
            let prepared = modern.call_prepared_with_request(&request, "hover", &json!({ "workspace": workspace, "file": file, "line": line, "column": column }),
                |answer| super::prepare_modern_tool_response(&request, &json!(7), answer)).unwrap();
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
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({"jsonrpc":"2.0","id":2,"method":"tools/call","params":{"name":"open","arguments":{"file":file}}}),
            json!({"jsonrpc":"2.0","id":3,"method":"tools/call","params":{"name":"authorityTransition","arguments":arguments}}),
        ]);
        let legacy = &replies[2]["result"];
        let twin: Value =
            serde_json::from_str(legacy["content"][0]["text"].as_str().unwrap()).unwrap();
        assert_eq!(twin, legacy["structuredContent"]);
        assert_eq!(twin["overall"], "noChange");
        let mut workspaces = super::Workspaces::confined(&std::env::temp_dir()).unwrap();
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
                super::prepare_modern_tool_response(&request, &json!(7), answer)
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
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi"
        );
        const GROWTH: &str = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi"
        );
        const CEILING: &str = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi"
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
                ["changed", "effectBreaking", "unchanged", "widened"],
            ),
        ] {
            let file = scratch(name, before);
            let arguments = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":2,"beforeColumn":7,"afterLine":2,"afterColumn":7});
            let replies = talk(&[
                initialize(1, super::LEGACY_PROTOCOL),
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
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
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
        let answer = &out[2]["result"];
        assert_eq!(answer["isError"], json!(false));
        assert_eq!(
            answer["structuredContent"]["allowed_effects"],
            json!(["io"])
        );
        // The text twin is what a model reads; the structure is what a program
        // parses. Both, always.
        assert!(
            answer["content"][0]["text"]
                .as_str()
                .expect("text")
                .contains("io")
        );
    }

    #[test]
    fn an_unknown_tool_is_a_protocol_error() {
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "nonsense", "arguments": {} },
            }),
        ]);
        assert_eq!(out[1]["error"]["code"], json!(-32602));
        assert!(out[1].get("result").is_none());
    }
    #[test]
    fn the_client_version_is_answered_when_it_is_one_we_speak() {
        let out = talk(&[initialize(1, "2024-11-05")]);
        assert_eq!(out[0]["result"]["protocolVersion"], json!("2024-11-05"));
        let out = talk(&[initialize(1, "1999-01-01")]);
        assert_eq!(
            out[0]["result"]["protocolVersion"],
            json!(super::LEGACY_PROTOCOL)
        );
        let out = talk(&[initialize(1, super::MODERN_PROTOCOL)]);
        assert_eq!(
            out[0]["result"]["protocolVersion"],
            json!(super::LEGACY_PROTOCOL),
            "the modern era is never negotiated through initialize"
        );
    }

    #[test]
    fn envelopes_and_lifecycle_are_protocol_state() {
        let out = talk(&[
            json!({ "id": 1, "method": "ping" }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "initialize",
                "params": { "protocolVersion": super::LEGACY_PROTOCOL },
            }),
            initialize(4, super::LEGACY_PROTOCOL),
            json!({ "jsonrpc": "2.0", "id": 5, "method": "tools/list" }),
            initialized(),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "tools/list" }),
            initialize(7, super::LEGACY_PROTOCOL),
            json!({ "jsonrpc": "2.0", "id": 6, "method": "ping" }),
        ]);
        assert_eq!(out[0]["error"]["code"], json!(-32600));
        assert_eq!(out[1]["error"]["code"], json!(-32002));
        assert_eq!(out[2]["error"]["code"], json!(-32602));
        assert_eq!(
            out[3]["result"]["protocolVersion"],
            json!(super::LEGACY_PROTOCOL)
        );
        assert_eq!(out[4]["error"]["code"], json!(-32002));
        assert!(out[5]["result"]["tools"].is_array());
        assert_eq!(out[6]["error"]["code"], json!(-32600));
        assert!(
            out[6]["error"]["message"]
                .as_str()
                .unwrap()
                .contains("exactly once")
        );
        assert_eq!(out[7]["id"], json!(6));
        assert_eq!(out[7]["result"], json!({}));
    }

    #[test]
    fn completed_request_ids_are_not_retained_as_session_state() {
        let mut messages = vec![initialize(1, super::LEGACY_PROTOCOL), initialized()];
        messages.extend(
            (0..2_048)
                .map(|_| json!({ "jsonrpc": "2.0", "id": 2, "method": "ping", "params": {} })),
        );
        let out = talk(&messages);
        assert_eq!(out.len(), 2_049);
        assert!(
            out[1..]
                .iter()
                .all(|message| { message["id"] == json!(2) && message["result"] == json!({}) })
        );
    }

    #[test]
    fn tool_protocol_errors_stay_outside_tool_results() {
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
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
        assert_eq!(out.len(), 6, "notifications never receive a response");
        for response in &out[1..4] {
            assert_eq!(response["error"]["code"], json!(-32602));
            assert!(response.get("result").is_none());
        }
        assert_eq!(out[4]["error"]["code"], json!(-32600));
        assert!(out[4].get("id").is_none());
        assert_eq!(out[5]["id"], json!(5));
        assert!(out[5]["result"].is_object());
    }

    #[test]
    fn a_failure_answers_in_both_shapes_too() {
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "diagnostics", "arguments": {} },
            }),
        ]);
        let answer = &out[1]["result"];
        assert_eq!(answer["isError"], json!(true));
        assert!(
            answer["structuredContent"]["error"].is_string(),
            "a program can parse the failure too: {answer}"
        );
    }

    #[test]
    fn the_schema_says_what_the_query_accepts() {
        let out = talk(&[
            initialize(1, super::LEGACY_PROTOCOL),
            initialized(),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ]);
        let tools = out[1]["result"]["tools"].as_array().expect("tools");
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
            .find(|t| t["name"] == json!("typeAt"))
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
        let mut out = Vec::new();
        super::run(
            &std::env::temp_dir(),
            &mut Cursor::new(input.into_bytes()),
            &mut out,
        )
        .expect("the server runs");
        let lines: Vec<Value> = String::from_utf8(out)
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
        let mut out = Vec::new();
        super::run_with_limit(
            super::Workspaces::confined(&std::env::temp_dir()).unwrap(),
            &mut Cursor::new(input.into_bytes()),
            &mut out,
            128,
        )
        .expect("the server runs");
        let lines: Vec<Value> = String::from_utf8(out)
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
}
