use std::io::Write;

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};
use wizc::service::{OPEN, QUERIES};

use crate::wire::{INVALID_PARAMS, METHOD_NOT_FOUND, write_line};

use super::replies::{
    prepare_modern_tool_response, publish_modern_tool_error, reply_modern, write_error,
};
use super::{
    CLOSE_WORKSPACE, Incoming, MAX_WORKSPACES, MODERN_PROTOCOL, SKILL_ENTRY, SKILL_RESOURCE,
    TOOL_LIST_TTL_MS, Workspaces, capabilities, has_cursor, read_resource, resources,
    tool_invocation, tools, valid_id,
};

const PROTOCOL_VERSION_KEY: &str = "io.modelcontextprotocol/protocolVersion";
const CLIENT_CAPABILITIES_KEY: &str = "io.modelcontextprotocol/clientCapabilities";
const CLIENT_INFO_KEY: &str = "io.modelcontextprotocol/clientInfo";
const LOG_LEVEL_KEY: &str = "io.modelcontextprotocol/logLevel";

pub(super) enum ModernMetadataError {
    Invalid(&'static str),
    Unsupported(String),
}

pub(super) fn dispatch_modern(
    profile: CompilerProfile,
    output: &mut dyn Write,
    id: Value,
    method: &str,
    params: Option<&serde_json::Map<String, Value>>,
    workspaces: &mut Workspaces,
) -> std::io::Result<()> {
    match method {
        "server/discover" => reply_modern(output, id, discover_result()),
        "tools/list" if has_cursor(params) => write_error(
            output,
            id,
            INVALID_PARAMS,
            "the tool list has no continuation cursor",
        ),
        "tools/list" => reply_modern(
            output,
            id,
            json!({
                "tools": tools(true),
                "ttlMs": TOOL_LIST_TTL_MS,
                "cacheScope": "public",
            }),
        ),
        "tools/call" => dispatch_modern_tool_call(profile, output, id, params, workspaces),
        "resources/list" if has_cursor(params) => write_error(
            output,
            id,
            INVALID_PARAMS,
            "the resource list has no continuation cursor",
        ),
        "resources/list" => reply_modern(
            output,
            id,
            json!({
                "resources": resources(),
                "ttlMs": TOOL_LIST_TTL_MS,
                "cacheScope": "public",
            }),
        ),
        "resources/read" => match read_resource(params) {
            Ok(contents) => reply_modern(output, id, contents),
            Err((code, message)) => write_error(output, id, code, message),
        },
        _ => write_error(
            output,
            id,
            METHOD_NOT_FOUND,
            format!("no method `{method}`"),
        ),
    }
}

pub(super) fn is_modern_attempt(incoming: &Incoming<'_>) -> bool {
    if incoming.method == "server/discover" {
        return true;
    }
    let Some(meta) = meta_field(incoming.params) else {
        return false;
    };
    let Some(meta) = meta.as_object() else {
        return true;
    };
    [
        PROTOCOL_VERSION_KEY,
        CLIENT_CAPABILITIES_KEY,
        CLIENT_INFO_KEY,
        LOG_LEVEL_KEY,
    ]
    .iter()
    .any(|name| meta.contains_key(*name))
}

pub(super) fn has_modern_protocol_field(params: Option<&serde_json::Map<String, Value>>) -> bool {
    meta_field(params)
        .and_then(Value::as_object)
        .is_some_and(|meta| meta.contains_key(PROTOCOL_VERSION_KEY))
}

pub(super) fn validate_modern_metadata(
    params: Option<&serde_json::Map<String, Value>>,
) -> Result<(), ModernMetadataError> {
    let meta =
        meta_field(params)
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
        .get(PROTOCOL_VERSION_KEY)
        .and_then(Value::as_str)
        .ok_or(ModernMetadataError::Invalid(
            "modern requests need a string protocol version in `_meta`",
        ))?;
    if version != MODERN_PROTOCOL {
        return Err(ModernMetadataError::Unsupported(version.to_string()));
    }
    let capabilities = meta
        .get(CLIENT_CAPABILITIES_KEY)
        .ok_or(ModernMetadataError::Invalid(
            "modern requests need client capabilities in `_meta`",
        ))?;
    if !valid_client_capabilities(capabilities) {
        return Err(ModernMetadataError::Invalid(
            "client capabilities in `_meta` have an invalid shape",
        ));
    }
    if meta
        .get(CLIENT_INFO_KEY)
        .is_some_and(|info| !valid_implementation(info))
    {
        return Err(ModernMetadataError::Invalid(
            "client info in `_meta` needs valid string `name` and `version` fields",
        ));
    }
    if meta
        .get(LOG_LEVEL_KEY)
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

fn discover_result() -> Value {
    json!({
        "supportedVersions": [MODERN_PROTOCOL],
        "capabilities": capabilities(),
        "instructions": format!(
            "Start with the Wizzy quickstart at `{SKILL_RESOURCE}{SKILL_ENTRY}`. \
             Call `{OPEN}` with a project `root` or a loose `file`. Pass its `workspace` handle to \
             source queries such as `members`, `holes` and `contextFor`. Call `{CLOSE_WORKSPACE}` \
             when finished; one compiler process holds up to {MAX_WORKSPACES} workspaces."
        ),
        "ttlMs": TOOL_LIST_TTL_MS,
        "cacheScope": "public",
    })
}

fn dispatch_modern_tool_call(
    profile: CompilerProfile,
    output: &mut dyn Write,
    id: Value,
    params: Option<&serde_json::Map<String, Value>>,
    workspaces: &mut Workspaces,
) -> std::io::Result<()> {
    let Some(params) = params else {
        return write_error(output, id, INVALID_PARAMS, "tools/call needs parameters");
    };
    if params.contains_key("task")
        || params.contains_key("requestState")
        || params.contains_key("inputResponses")
    {
        return write_error(
            output,
            id,
            INVALID_PARAMS,
            "continued or task-augmented tool calls are not supported",
        );
    }
    let (name, arguments) = match tool_invocation(params) {
        Ok(invocation) => invocation,
        Err(message) => return write_error(output, id, INVALID_PARAMS, message),
    };
    if name != CLOSE_WORKSPACE && !QUERIES.iter().any(|query| query.name == name) {
        return write_error(output, id, INVALID_PARAMS, format!("unknown tool `{name}`"));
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
        Ok(payload) => write_line(output, &payload),
        Err(error) => publish_modern_tool_error(output, &request, &id, error),
    }
}

fn meta_field(params: Option<&serde_json::Map<String, Value>>) -> Option<&Value> {
    params?.get("_meta")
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

fn valid_client_capabilities(value: &Value) -> bool {
    let Some(capabilities) = value.as_object() else {
        return false;
    };
    let all_objects = |object: &serde_json::Map<String, Value>, names: &[&str]| {
        names
            .iter()
            .all(|name| object.get(*name).is_none_or(Value::is_object))
    };
    if !all_objects(
        capabilities,
        &[
            "roots",
            "sampling",
            "elicitation",
            "experimental",
            "extensions",
        ],
    ) {
        return false;
    }
    if let Some(sampling) = capabilities.get("sampling").and_then(Value::as_object)
        && !all_objects(sampling, &["context", "tools"])
    {
        return false;
    }
    if let Some(elicitation) = capabilities.get("elicitation").and_then(Value::as_object)
        && !all_objects(elicitation, &["form", "url"])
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

fn valid_log_level(value: &Value) -> bool {
    matches!(
        value.as_str(),
        Some(
            "debug" | "info" | "notice" | "warning" | "error" | "critical" | "alert" | "emergency"
        )
    )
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

fn valid_meta_label(label: &str) -> bool {
    let bytes = label.as_bytes();
    bytes.first().is_some_and(u8::is_ascii_alphabetic)
        && bytes.last().is_some_and(u8::is_ascii_alphanumeric)
        && bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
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
