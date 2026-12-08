//! `wzi mcp`: the Model Context Protocol over the catalogued compiler queries.
//! The modern protocol adds only its explicit workspace release.

mod modern;
mod replies;

use std::io::{BufRead, Write};
use std::path::Path;
use std::sync::Arc;

use serde_json::{Value, json};
use wizc::admission::{checked_capacity, checked_sum, request_size};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::service::{
    OPEN, ParamKind, ParamRule, QUERIES, Query, QueryAnswer, QueryError, Service,
    prepare_query_answer, request_error,
};

use crate::wire::{
    INVALID_PARAMS, INVALID_REQUEST, Line, MAX_MESSAGE_BYTES, METHOD_NOT_FOUND, NOT_INITIALIZED,
    PARSE_ERROR, UNSUPPORTED_PROTOCOL_VERSION, write_line,
};

use modern::{
    ModernMetadataError, dispatch_modern, has_modern_protocol_field, is_modern_attempt,
    validate_modern_metadata,
};
use replies::{
    prepare_legacy_tool_response, publish_legacy_tool_error, reply_legacy, server_info,
    write_error, write_error_data, write_request_error,
};

const MODERN_PROTOCOL: &str = "2026-07-28";
const LEGACY_PROTOCOL: &str = "2025-11-25";
const TOOL_LIST_TTL_MS: u64 = 3_600_000;
const MAX_WORKSPACES: usize = 32;
const CLOSE_WORKSPACE: &str = "closeWorkspace";
const WORKSPACE_KEY: &str = "workspace";
const HANDLE_BYTES: usize = 35;
const RESOURCE_NOT_FOUND: i32 = -32002;
const SKILL_RESOURCE: &str = "wizzy://skill/";

const LEGACY_PROTOCOLS: &[&str] = &[LEGACY_PROTOCOL, "2025-06-18", "2025-03-26", "2024-11-05"];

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

struct Incoming<'method> {
    id: Option<Value>,
    method: &'method str,
    params: Option<&'method serde_json::Map<String, Value>>,
}

struct Connection {
    profile: CompilerProfile,
    phase: Phase,
    era: WireEra,
    legacy_service: Service,
    workspaces: Workspaces,
}

impl Connection {
    fn new(profile: CompilerProfile, workspaces: Workspaces) -> Self {
        Self {
            profile,
            phase: Phase::AwaitingInitialize,
            era: WireEra::Undecided,
            legacy_service: workspaces.service(),
            workspaces,
        }
    }

    fn answer(&mut self, output: &mut dyn Write, incoming: Incoming<'_>) -> std::io::Result<()> {
        if incoming.method == "notifications/cancelled" {
            return write_request_error(
                output,
                incoming.id,
                INVALID_REQUEST,
                "cancelled is a notification",
            );
        }
        let modern_attempt = is_modern_attempt(&incoming);
        if self.era != WireEra::Modern && !modern_attempt {
            if incoming.method == "initialize" {
                if initialize_legacy(output, incoming, &mut self.phase)? {
                    self.era = WireEra::Legacy;
                }
                return Ok(());
            }
            if incoming.method == "notifications/initialized" {
                return initialized_legacy(output, incoming, &mut self.phase);
            }
        }
        if self.era == WireEra::Legacy && modern_attempt {
            return write_request_error(
                output,
                incoming.id,
                INVALID_REQUEST,
                "the stdio process uses the legacy MCP era",
            );
        }
        if self.era == WireEra::Modern || modern_attempt {
            return self.answer_modern(output, incoming);
        }
        dispatch_legacy(
            self.profile,
            output,
            incoming,
            self.phase,
            &mut self.legacy_service,
        )
    }

    fn answer_modern(
        &mut self,
        output: &mut dyn Write,
        incoming: Incoming<'_>,
    ) -> std::io::Result<()> {
        let Incoming { id, method, params } = incoming;
        let Some(id) = id else {
            return Ok(());
        };
        match validate_modern_metadata(params) {
            Ok(()) => {
                self.era = WireEra::Modern;
                dispatch_modern(
                    self.profile,
                    output,
                    id,
                    method,
                    params,
                    &mut self.workspaces,
                )
            }
            Err(ModernMetadataError::Invalid(message)) => {
                if has_modern_protocol_field(params) {
                    self.era = WireEra::Modern;
                }
                write_error(output, id, INVALID_PARAMS, message)
            }
            Err(ModernMetadataError::Unsupported(requested)) => {
                self.era = WireEra::Modern;
                write_error_data(
                    output,
                    id,
                    UNSUPPORTED_PROTOCOL_VERSION,
                    "Unsupported protocol version",
                    &json!({
                        "supported": [MODERN_PROTOCOL],
                        "requested": requested,
                    }),
                )
            }
        }
    }
}

struct Workspace {
    handle: String,
    service: Service,
}

struct Workspaces {
    open: Vec<Workspace>,
    root: Arc<wizc::project::ConfinedSourceRoot>,
}

impl Workspaces {
    fn confined(root: &Path) -> std::io::Result<Self> {
        let root = wizc::project::ConfinedSourceRoot::open(root).map_err(|error| {
            wizc::diagnostics::raised(
                std::io::ErrorKind::Other,
                format!("cannot confine to `{}`: {error}", root.display()),
            )
        })?;
        Ok(Self {
            open: Vec::new(),
            root: Arc::new(root),
        })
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
                getrandom::fill(bytes).map_err(|_| {
                    request_error(
                        request,
                        format_args!(
                            "cannot create a workspace handle: the system's random source failed"
                        ),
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
        let moved_work = request_size(request, self.open.len())?;
        request.work(checked_sum(request, moved_work, 2)?)?;
        let mut next_open = Vec::new();
        let mut capacity = 0;
        let required = checked_capacity(request, self.open.len(), 1)?;
        request.reserve_vec(&mut next_open, &mut capacity, required)?;
        request.work(1)?;
        let response =
            service.call_prepared_with_request(request, OPEN, arguments, &[], |result| {
                prepare_opened_workspace(request, result, &handle, prepare)
            })?;
        next_open.append(&mut self.open);
        next_open.push(Workspace { handle, service });
        self.open = next_open;
        Ok(response)
    }

    /// A service confined like this server; a root that no longer exists is refused, not widened.
    fn service(&self) -> Service {
        Service::within(Arc::clone(&self.root))
    }

    fn fresh_handle(
        &self,
        request: &CompilerRequest,
        mut fill: impl FnMut(&mut [u8; 16]) -> Result<(), QueryError>,
    ) -> Result<String, QueryError> {
        for _ in 0..4 {
            request.work(3)?;
            let mut bytes = [0_u8; 16];
            fill(&mut bytes)?;
            let handle = encode_handle(request, bytes)?;
            if self.is_unused_handle(request, &handle)? {
                return Ok(handle);
            }
        }
        Err(request_error(
            request,
            format_args!("cannot create a unique workspace handle"),
        ))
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
            OPEN => self.open(request, arguments, prepare),
            CLOSE_WORKSPACE => self.close(request, arguments, prepare),
            _ if QUERIES
                .iter()
                .any(|query| query.name == name && !query.needs_program()) =>
            {
                self.service()
                    .call_prepared_with_request(request, name, arguments, &[], prepare)
            }
            _ => self.in_workspace(request, name, arguments, prepare),
        }
    }

    fn is_unused_handle(
        &self,
        request: &CompilerRequest,
        handle: &str,
    ) -> Result<bool, CompilerError> {
        for workspace in &self.open {
            request.work(1)?;
            request.lookup(HANDLE_BYTES as u64)?;
            if workspace.handle == handle {
                return Ok(false);
            }
        }
        Ok(true)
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
        request.lookup(WORKSPACE_KEY.len() as u64)?;
        let handle = arguments
            .get(WORKSPACE_KEY)
            .and_then(Value::as_str)
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("`closeWorkspace` needs a string `workspace`"),
                )
            })?;
        let index = self.workspace_index(request, handle)?;
        let shifted = request_size(request, self.open.len() - index)?;
        let retirement = workspace_retirement_work(request, &self.open[index])?;
        request.work(checked_sum(request, shifted, retirement)?)?;
        let response = prepare_query_answer(request, QueryAnswer::Closed, prepare)?;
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
        request.lookup(WORKSPACE_KEY.len() as u64)?;
        let handle = object
            .get(WORKSPACE_KEY)
            .and_then(Value::as_str)
            .ok_or_else(|| {
                request_error(request, format_args!("`{name}` needs a string `workspace`"))
            })?;
        let index = self.workspace_index(request, handle)?;
        let workspace = &mut self.open[index];
        workspace.service.call_prepared_with_request(
            request,
            name,
            arguments,
            &["workspace"],
            prepare,
        )
    }

    fn workspace_index(
        &self,
        request: &CompilerRequest,
        handle: &str,
    ) -> Result<usize, QueryError> {
        let handle_len = request_size(request, handle.len())?;
        for (index, workspace) in self.open.iter().enumerate() {
            request.work(1)?;
            request.lookup(handle_len)?;
            if workspace.handle == handle {
                return Ok(index);
            }
        }
        Err(request_error(
            request,
            format_args!("unknown or closed workspace `{handle}`"),
        ))
    }
}

pub(crate) fn run_with_profile(
    profile: CompilerProfile,
    root: &Path,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> std::io::Result<()> {
    run_with_limits(
        profile,
        Workspaces::confined(root)?,
        input,
        output,
        MAX_MESSAGE_BYTES,
    )
}

fn initialize_legacy(
    output: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: &mut Phase,
) -> std::io::Result<bool> {
    let Some(id) = incoming.id else {
        return Ok(false);
    };
    if *phase != Phase::AwaitingInitialize {
        write_error(
            output,
            id,
            INVALID_REQUEST,
            "initialize may be sent exactly once",
        )?;
        return Ok(false);
    }
    let asked = match initialize_version(incoming.params) {
        Ok(version) => version,
        Err(message) => {
            write_error(output, id, INVALID_PARAMS, message)?;
            return Ok(false);
        }
    };
    let speaking = if LEGACY_PROTOCOLS.contains(&asked) {
        asked
    } else {
        LEGACY_PROTOCOL
    };
    reply_legacy(output, Some(id), &legacy_initialize_result(speaking))?;
    *phase = Phase::AwaitingInitialized;
    Ok(true)
}

fn initialized_legacy(
    output: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: &mut Phase,
) -> std::io::Result<()> {
    if incoming.id.is_none() && *phase == Phase::AwaitingInitialized {
        *phase = Phase::Ready;
        return Ok(());
    }
    write_request_error(
        output,
        incoming.id,
        INVALID_REQUEST,
        "initialized is a notification",
    )
}

fn dispatch_legacy(
    profile: CompilerProfile,
    output: &mut dyn Write,
    incoming: Incoming<'_>,
    phase: Phase,
    service: &mut Service,
) -> std::io::Result<()> {
    if incoming.method == "ping" {
        return reply_legacy(output, incoming.id, &json!({}));
    }
    if phase != Phase::Ready {
        return write_request_error(
            output,
            incoming.id,
            NOT_INITIALIZED,
            "server is not initialized",
        );
    }
    match incoming.method {
        "tools/list" if has_cursor(incoming.params) => write_request_error(
            output,
            incoming.id,
            INVALID_PARAMS,
            "the tool list has no continuation cursor",
        ),
        "tools/list" => reply_legacy(output, incoming.id, &json!({ "tools": tools(false) })),
        "tools/call" => dispatch_legacy_tool_call(profile, output, incoming, service),
        "resources/list" if has_cursor(incoming.params) => write_request_error(
            output,
            incoming.id,
            INVALID_PARAMS,
            "the resource list has no continuation cursor",
        ),
        "resources/list" => reply_legacy(output, incoming.id, &json!({ "resources": resources() })),
        "resources/read" => match read_resource(incoming.params) {
            Ok(contents) => reply_legacy(output, incoming.id, &contents),
            Err((code, message)) => write_request_error(output, incoming.id, code, message),
        },
        _ => match incoming.id {
            Some(id) => write_error(
                output,
                id,
                METHOD_NOT_FOUND,
                format!("no method `{}`", incoming.method),
            ),
            None => Ok(()),
        },
    }
}

fn prepare_opened_workspace<'request, R>(
    request: &'request CompilerRequest,
    opened: &QueryAnswer<'request>,
    handle: &str,
    prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
) -> Result<R, QueryError> {
    let QueryAnswer::Files {
        files,
        workspace: None,
    } = opened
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
            request.work(1)?;
        }
        request.work(1)?;
        let file = request.copy_prepaid_text(file)?;
        request.push_vec(&mut copied, &mut copied_capacity, file)?;
    }
    prepare_query_answer(
        request,
        QueryAnswer::Files {
            files: copied,
            workspace: Some(request.copy_prepaid_text(handle)?),
        },
        prepare,
    )
}

fn encode_handle(request: &CompilerRequest, bytes: [u8; 16]) -> Result<String, CompilerError> {
    const HEX: &[u8; 16] = b"0123456789abcdef";

    request.work(3)?;
    let mut encoded = [b'0'; HANDLE_BYTES];
    encoded[..3].copy_from_slice(b"ws_");
    for (index, byte) in bytes.into_iter().enumerate() {
        encoded[3 + index * 2] = HEX[usize::from(byte >> 4)];
        encoded[4 + index * 2] = HEX[usize::from(byte & 0x0f)];
    }
    request.work(HANDLE_BYTES as u64)?;
    let encoded =
        std::str::from_utf8(&encoded).map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    request.copy_text(encoded)
}

fn workspace_retirement_work(
    request: &CompilerRequest,
    workspace: &Workspace,
) -> Result<u64, CompilerError> {
    request.work(2)?;
    checked_sum(
        request,
        2,
        workspace.service.retirement_work_with_request(request)?,
    )
}

fn run_with_limits(
    profile: CompilerProfile,
    workspaces: Workspaces,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    let mut connection = Connection::new(profile, workspaces);
    loop {
        let line = match crate::wire::read_line_with_limit(input, message_limit)? {
            Line::Bytes(line) => line,
            Line::Eof => return Ok(()),
            Line::TooLong => {
                write_error(
                    output,
                    Value::Null,
                    PARSE_ERROR,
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
                write_error(
                    output,
                    Value::Null,
                    PARSE_ERROR,
                    format!("parse error: {error}"),
                )?;
                continue;
            }
        };
        let error_id = readable_id(&message).cloned().unwrap_or(Value::Null);
        let incoming = match parse_incoming(&message) {
            Ok(incoming) => incoming,
            Err(message) => {
                write_error(output, error_id, INVALID_REQUEST, message)?;
                continue;
            }
        };
        connection.answer(output, incoming)?;
    }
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

fn legacy_initialize_result(speaking: &str) -> Value {
    json!({
        "protocolVersion": speaking,
        "capabilities": capabilities(),
        "serverInfo": server_info(),
        "instructions": format!(
            "Read the resource `{SKILL_RESOURCE}references/language.md` before writing Wizzy. \
             Ask the Wizzy compiler what it knows. Call `{OPEN}` with a project `root` for \
             semantic rename, or with a loose `file` for file-local queries; every other tool \
             then answers about what is open."
        ),
    })
}

fn capabilities() -> Value {
    json!({
        "tools": { "listChanged": false },
        "resources": { "listChanged": false },
    })
}

// The skill this toolchain carries, so a client with no files of it can still read the language.
fn resources() -> Vec<Value> {
    crate::skill::files()
        .map(|(name, _)| {
            json!({
                "uri": format!("{SKILL_RESOURCE}{name}"),
                "name": name,
                "mimeType": mime_type(name),
            })
        })
        .collect()
}

fn read_resource(params: Option<&serde_json::Map<String, Value>>) -> Result<Value, (i32, String)> {
    let uri = params
        .and_then(|params| params.get("uri"))
        .and_then(Value::as_str)
        .ok_or((
            INVALID_PARAMS,
            "resources/read needs a string `uri`".to_string(),
        ))?;
    let (name, text) = uri
        .strip_prefix(SKILL_RESOURCE)
        .and_then(|wanted| crate::skill::files().find(|(name, _)| *name == wanted))
        .ok_or_else(|| (RESOURCE_NOT_FOUND, format!("no resource `{uri}`")))?;
    Ok(json!({
        "contents": [{ "uri": uri, "mimeType": mime_type(name), "text": text }],
    }))
}

fn mime_type(name: &str) -> &'static str {
    if Path::new(name)
        .extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("md"))
    {
        "text/markdown"
    } else {
        "text/plain"
    }
}

fn has_cursor(params: Option<&serde_json::Map<String, Value>>) -> bool {
    params.is_some_and(|params| params.contains_key("cursor"))
}

fn tools(modern: bool) -> Vec<Value> {
    let mut tools: Vec<Value> = QUERIES
        .iter()
        .map(|query| {
            json!({
                "name": query.name,
                "description": tool_description(query, modern),
                "inputSchema": input_schema(query, modern),
            })
        })
        .collect();
    if modern {
        tools.push(close_workspace_tool());
    }
    tools
}

fn dispatch_legacy_tool_call(
    profile: CompilerProfile,
    output: &mut dyn Write,
    incoming: Incoming<'_>,
    service: &mut Service,
) -> std::io::Result<()> {
    let Some(id) = incoming.id else {
        return Ok(());
    };
    let Some(params) = incoming.params else {
        return write_error(output, id, INVALID_PARAMS, "tools/call needs parameters");
    };
    if params.contains_key("task") {
        return write_error(
            output,
            id,
            INVALID_PARAMS,
            "task-augmented tool calls are not supported",
        );
    }
    let (name, arguments) = match tool_invocation(params) {
        Ok(invocation) => invocation,
        Err(message) => return write_error(output, id, INVALID_PARAMS, message),
    };
    if !QUERIES.iter().any(|query| query.name == name) {
        return write_error(output, id, INVALID_PARAMS, format!("unknown tool `{name}`"));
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
        Ok(payload) => write_line(output, &payload),
        Err(error) => publish_legacy_tool_error(output, &request, &id, error),
    }
}

fn readable_id(message: &Value) -> Option<&Value> {
    message.as_object()?.get("id").filter(|id| valid_id(id))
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

fn tool_description(query: &Query, modern: bool) -> String {
    let mut description = query.summary.to_string();
    if modern && query.needs_program() {
        description.push_str(" Pass the `workspace` returned by `open`.");
    } else if !modern && query.needs_program() {
        description.push_str(" Call `open` first.");
    }
    let mut groups: Vec<&str> = Vec::new();
    for param in query.params {
        if let ParamRule::ExactlyOne(group) = param.rule
            && !groups.contains(&group)
        {
            groups.push(group);
            let members: Vec<String> = query
                .params
                .iter()
                .filter(|member| member.rule == param.rule)
                .map(|member| format!("`{}`", member.name))
                .collect();
            description.push_str(" Give exactly one of ");
            description.push_str(&members.join(" or "));
            description.push('.');
        }
    }
    if modern && query.name == OPEN {
        description.push_str(" It returns a process-local handle valid until `");
        description.push_str(CLOSE_WORKSPACE);
        description.push_str("` or exit.");
    }
    description
}

fn input_schema(query: &Query, modern: bool) -> Value {
    let mut properties = serde_json::Map::new();
    let mut required = Vec::new();
    let mut exclusive: Vec<(&str, Vec<&str>)> = Vec::new();
    for param in query.params {
        let schema = match param.kind {
            ParamKind::String => json!({
                "type": "string",
                "description": param.about,
            }),
            ParamKind::UnsignedInteger => json!({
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
    if modern && query.needs_program() {
        properties.insert("workspace".to_string(), workspace_property());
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
        schema["allOf"] = exclusive
            .into_iter()
            .map(|(_, members)| one_of_required(members))
            .collect();
    }
    schema
}

fn close_workspace_tool() -> Value {
    json!({
        "name": CLOSE_WORKSPACE,
        "description": "Release a workspace handle and its compiler state.",
        "inputSchema": {
            "$schema": "https://json-schema.org/draft/2020-12/schema",
            "type": "object",
            "properties": { "workspace": workspace_property() },
            "required": ["workspace"],
            "additionalProperties": false,
        },
    })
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

fn valid_id(id: &Value) -> bool {
    id.is_string() || id.as_i64().is_some() || id.as_u64().is_some()
}

fn workspace_property() -> Value {
    json!({
        "type": "string",
        "description": "the handle returned by `open`",
    })
}

fn one_of_required(members: Vec<&str>) -> Value {
    let alternatives = members
        .into_iter()
        .map(|name| json!({ "required": [name] }))
        .collect::<Vec<_>>();
    json!({ "oneOf": alternatives })
}

#[cfg(test)]
mod tests;
