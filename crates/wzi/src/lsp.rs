//! `wzi lsp`: the Language Server Protocol over the same queries.
//!
//! LSP is a shape, not a source of truth: every answer below is one call into
//! [`crate::queries`], translated into what an editor expects. Nothing here
//! knows anything the CLI does not.
//!
//! Two translations are the server's own work and nobody else's. Positions
//! cross the wire in **UTF-16** code units, which is what LSP counts by
//! default and what the compiler does not, so every position converts in and
//! every range converts out. And a URI is not a path: it arrives
//! percent-encoded and has to leave that way, or a client matching documents
//! by string drops the diagnostics on the floor.

use std::collections::{HashMap, HashSet};
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, mpsc};

use serde_json::{Value, json};
use wizc::api::{FileDiagnostic, SourcePositions};
use wizc::compiler_control::{CancellationHandle, CompilerError, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Severity;

use crate::queries::{QueryError, Service, WorkspaceView};
use crate::wire::{DetailedLine, LineEnding, MAX_MESSAGE_BYTES};

const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;

pub fn run(input: impl BufRead + Send + 'static, out: &mut dyn Write) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.lsp");
    let mut service = Service::new();
    let mut versions = HashMap::new();
    let mut document_uris = HashMap::new();
    let mut published_uris = HashMap::new();
    let mut client_capabilities = ClientCapabilities::default();
    let mut initialized = false;
    let mut client_initialized = false;
    let mut shutting_down = false;
    let cancellations = Arc::new(Cancellations::default());
    let frames = read_frames(input, Arc::clone(&cancellations))?;
    loop {
        let message = match frames.recv() {
            Ok(Frame::Message(message)) => message,
            Ok(Frame::Eof) | Err(mpsc::RecvError) => return Ok(()),
            // A bad frame is not a reason to vanish: an editor cannot tell a
            // crashed server from a quiet one.
            Ok(Frame::Malformed(why)) => {
                error(out, Value::Null, -32700, &why)?;
                continue;
            }
            Ok(Frame::Unrecoverable(why)) => {
                error(out, Value::Null, -32700, &why)?;
                return Ok(());
            }
            Ok(Frame::Io(error)) => return Err(error),
        };
        let MessageParts { id, method, params } = match message_parts(message) {
            Ok(parts) => parts,
            Err(failure) => {
                error(out, failure.id, failure.code, failure.message)?;
                continue;
            }
        };
        if let Some(id) = &id
            && cancellations.dequeue(id)
        {
            error(out, id.clone(), -32800, "the request was cancelled")?;
            continue;
        }

        let known_notification = notification_method(&method);
        let known_request = request_method(&method);
        if known_notification && id.is_some() {
            error(
                out,
                id.clone().unwrap_or(Value::Null),
                -32600,
                &format!("`{method}` is a notification and must not carry an id"),
            )?;
            continue;
        }
        if known_request && id.is_none() {
            continue;
        }
        if !params.is_object() && !params.is_array() {
            if let Some(id) = id {
                error(out, id, -32602, "LSP method parameters must be structured")?;
            } else if known_notification {
                show_error(out, "notification parameters must be structured")?;
            }
            continue;
        }
        if params.is_array() && (known_request || known_notification) {
            if let Some(id) = id {
                error(
                    out,
                    id,
                    -32602,
                    "standard LSP method parameters must be an object",
                )?;
            } else {
                show_error(
                    out,
                    "standard LSP notification parameters must be an object",
                )?;
            }
            continue;
        }

        if shutting_down && method != "exit" {
            if let Some(id) = id {
                error(out, id, -32600, "the server is shutting down")?;
            }
            continue;
        }
        if initialized
            && !client_initialized
            && method != "initialize"
            && method != "initialized"
            && method != "shutdown"
            && method != "exit"
        {
            if let Some(id) = id {
                error(out, id, -32002, "the client has not sent `initialized`")?;
            }
            continue;
        }
        if !initialized && method != "initialize" && method != "exit" {
            if let Some(id) = id {
                error(out, id, -32002, "the server is not initialized")?;
            }
            continue;
        }

        let request = CompilerRequest::new(CompilerProfile::default());
        let _in_flight = id
            .as_ref()
            .map(|id| cancellations.begin(id, request.cancel_handle()));
        match method.as_str() {
            "$/cancelRequest" => {}
            "initialize" => {
                if initialized {
                    if let Some(id) = id {
                        error(out, id, -32600, "the server is already initialized")?;
                    }
                    continue;
                }
                if id.is_none() {
                    error(out, Value::Null, -32600, "initialize must be a request")?;
                    continue;
                }
                let capabilities = match ClientCapabilities::from_initialize(&params) {
                    Ok(capabilities) => capabilities,
                    Err(message) => {
                        invalid_params(out, id, &message)?;
                        continue;
                    }
                };
                let root = match root_path(&params) {
                    Ok(root) => root,
                    Err(message) => {
                        invalid_params(out, id, &message)?;
                        continue;
                    }
                };
                let code_action_provider = if capabilities.code_action_literals {
                    json!({ "codeActionKinds": ["quickfix"] })
                } else {
                    json!(false)
                };
                let result = json!({
                    "capabilities": {
                        "textDocumentSync": { "openClose": true, "change": 1, "save": true },
                        "positionEncoding": "utf-16",
                        "hoverProvider": true,
                        "definitionProvider": true,
                        "renameProvider": true,
                        "completionProvider": { "triggerCharacters": ["."] },
                        "documentFormattingProvider": true,
                        "codeActionProvider": code_action_provider,
                    },
                    "serverInfo": { "name": "wzi", "version": env!("CARGO_PKG_VERSION") },
                });
                match prepare_initialize(
                    &request,
                    &mut service,
                    root.as_deref(),
                    id.as_ref(),
                    &result,
                ) {
                    Ok((response, warning)) => {
                        client_capabilities = capabilities;
                        initialized = true;
                        if let Some(body) = response {
                            write_prepared_message(out, &body)?;
                        }
                        if let Some(body) = warning {
                            write_prepared_message(out, &body)?;
                        }
                    }
                    Err(error) => request_failed(out, id, &error)?,
                }
            }
            "initialized" => {
                if client_initialized {
                    show_error(out, "the client sent `initialized` more than once")?;
                    continue;
                }
                client_initialized = publish(
                    &request,
                    &mut service,
                    out,
                    &mut document_uris,
                    &mut versions,
                    &mut published_uris,
                )?;
            }
            "shutdown" => {
                shutting_down = true;
                reply(out, id, Value::Null)?;
            }
            // LSP: exiting without a `shutdown` first is a failure.
            "exit" => {
                return if shutting_down {
                    Ok(())
                } else {
                    Err(std::io::Error::other("exit without shutdown"))
                };
            }
            "textDocument/didOpen" => {
                let (uri, path) = match document(&params) {
                    Ok(document) => document,
                    Err(message) => {
                        show_error(out, &format!("document was not opened: {message}"))?;
                        continue;
                    }
                };
                let Some(text) = params.pointer("/textDocument/text").and_then(Value::as_str)
                else {
                    show_error(
                        out,
                        "document was not opened: didOpen needs textDocument.text",
                    )?;
                    continue;
                };
                if !params
                    .pointer("/textDocument/languageId")
                    .is_some_and(Value::is_string)
                {
                    show_error(
                        out,
                        "document was not opened: didOpen needs textDocument.languageId",
                    )?;
                    continue;
                }
                let version = match document_version(&params) {
                    Ok(version) => version,
                    Err(message) => {
                        show_error(out, &format!("document was not opened: {message}"))?;
                        continue;
                    }
                };
                let key = version_key(&path);
                if versions.contains_key(&key) {
                    show_error(out, "document was not opened: it is already open")?;
                    continue;
                }
                let mut next_document_uris = document_uris.clone();
                let mut next_versions = versions.clone();
                next_document_uris.insert(key.clone(), uri);
                next_versions.insert(key, version);
                match prepare_documents(
                    &request,
                    &mut service,
                    DocumentChange::Open {
                        file: &path,
                        source: text,
                    },
                    next_document_uris,
                    next_versions,
                    &published_uris,
                ) {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(message) => show_error(out, &format!("document reload failed: {message}"))?,
                }
            }
            "textDocument/didChange" => {
                let (_, path) = match document(&params) {
                    Ok(document) => document,
                    Err(message) => {
                        show_error(out, &format!("document was not changed: {message}"))?;
                        continue;
                    }
                };
                let key = version_key(&path);
                let Some(current_version) = versions.get(&key).copied() else {
                    show_error(out, "document was not changed: it is not open")?;
                    continue;
                };
                let version = match document_version(&params) {
                    Ok(version) => version,
                    Err(message) => {
                        show_error(out, &format!("document was not changed: {message}"))?;
                        continue;
                    }
                };
                if version <= current_version {
                    show_error(
                        out,
                        &format!(
                            "document was not changed: version {version} does not follow \
                             {current_version}"
                        ),
                    )?;
                    continue;
                }
                // Full sync makes an empty change list a no-op. Every event
                // must be a complete replacement; if there are several, the
                // last is the state the client finished with.
                let Some(changes) = params.get("contentChanges").and_then(Value::as_array) else {
                    show_error(
                        out,
                        "document was not changed: didChange needs contentChanges",
                    )?;
                    continue;
                };
                if changes.is_empty() {
                    let mut next_versions = versions.clone();
                    next_versions.insert(key, version);
                    match prepare_documents(
                        &request,
                        &mut service,
                        DocumentChange::Unchanged,
                        document_uris.clone(),
                        next_versions,
                        &published_uris,
                    ) {
                        Ok(prepared) => prepared.commit(
                            out,
                            &mut document_uris,
                            &mut versions,
                            &mut published_uris,
                        )?,
                        Err(message) => {
                            show_error(out, &format!("diagnostics were not published: {message}"))?
                        }
                    }
                    continue;
                }
                if changes
                    .iter()
                    .any(|change| change.get("range").is_some() || !change["text"].is_string())
                {
                    show_error(
                        out,
                        "document was not changed: the server accepts only full-document changes",
                    )?;
                    continue;
                }
                let text = changes
                    .last()
                    .and_then(|change| change["text"].as_str())
                    .expect("validated full-document change");
                let mut next_versions = versions.clone();
                next_versions.insert(key, version);
                match prepare_documents(
                    &request,
                    &mut service,
                    DocumentChange::Open {
                        file: &path,
                        source: text,
                    },
                    document_uris.clone(),
                    next_versions,
                    &published_uris,
                ) {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(message) => show_error(out, &format!("document reload failed: {message}"))?,
                }
            }
            "textDocument/didSave" => {
                let (_, path) = match document(&params) {
                    Ok(document) => document,
                    Err(message) => {
                        show_error(out, &format!("document was not saved: {message}"))?;
                        continue;
                    }
                };
                if !versions.contains_key(&version_key(&path)) {
                    show_error(out, "document was not saved: it is not open")?;
                    continue;
                }
                let change = match params.get("text") {
                    Some(Value::String(text)) => DocumentChange::Open {
                        file: &path,
                        source: text,
                    },
                    Some(_) => {
                        show_error(out, "document was not saved: text must be a string")?;
                        continue;
                    }
                    None => DocumentChange::Unchanged,
                };
                match prepare_documents(
                    &request,
                    &mut service,
                    change,
                    document_uris.clone(),
                    versions.clone(),
                    &published_uris,
                ) {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(message) => {
                        show_error(out, &format!("document save reload failed: {message}"))?
                    }
                }
            }
            "textDocument/didClose" => {
                let (_, path) = match document(&params) {
                    Ok(document) => document,
                    Err(message) => {
                        show_error(out, &format!("document was not closed: {message}"))?;
                        continue;
                    }
                };
                let key = version_key(&path);
                if !versions.contains_key(&key) {
                    show_error(out, "document was not closed: it is not open")?;
                    continue;
                }
                if !document_uris.contains_key(&key) {
                    show_error(out, "document was not closed: its open URI is missing")?;
                    continue;
                }
                let mut next_document_uris = document_uris.clone();
                let mut next_versions = versions.clone();
                next_document_uris.remove(&key);
                next_versions.remove(&key);
                match prepare_documents(
                    &request,
                    &mut service,
                    DocumentChange::Close { file: &path },
                    next_document_uris,
                    next_versions,
                    &published_uris,
                ) {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(message) => show_error(out, &format!("document close failed: {message}"))?,
                }
            }
            "textDocument/hover" => {
                let position = match lsp_position(&params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_invalid_params(out, &request, id, &message)?;
                        continue;
                    }
                };
                match at(&request, &service, &position, "hover") {
                    Ok(value) if value.is_null() => publish_reply(out, &request, id, Value::Null)?,
                    Ok(value) => match hover_text(&value) {
                        Ok(text) => publish_reply(
                            out,
                            &request,
                            id,
                            json!({ "contents": { "kind": "markdown", "value": text } }),
                        )?,
                        Err(message) => publish_request_failed(out, &request, id, &message)?,
                    },
                    Err(message) => publish_query_failed(out, &request, id, &message)?,
                }
            }
            "textDocument/definition" => {
                let position = match lsp_position(&params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_invalid_params(out, &request, id, &message)?;
                        continue;
                    }
                };
                match at(&request, &service, &position, "definition") {
                    Ok(value) if value.is_null() => publish_reply(out, &request, id, Value::Null)?,
                    Ok(value) => match definition_location(&service, &document_uris, &value) {
                        Ok(location) => publish_reply(out, &request, id, location)?,
                        Err(message) => publish_request_failed(out, &request, id, &message)?,
                    },
                    Err(message) => publish_query_failed(out, &request, id, &message)?,
                }
            }
            "textDocument/rename" => match rename_at(&request, &service, &params) {
                Ok(change) => match workspace_edit(
                    &service,
                    &versions,
                    &document_uris,
                    client_capabilities,
                    &change,
                ) {
                    Ok(edit) => publish_reply(out, &request, id, edit)?,
                    Err(message) => {
                        publish_request_failed(out, &request, id, &message)?;
                    }
                },
                Err(message) => publish_query_failed(out, &request, id, &message)?,
            },
            "textDocument/completion" => {
                let position = match lsp_position(&params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_invalid_params(out, &request, id, &message)?;
                        continue;
                    }
                };
                // After a `.`, offer only what can follow it; everywhere else,
                // offer everything nameable. A real member position may have
                // no legal candidates, which is distinct from being elsewhere.
                let member_context = match member_context(&request, &service, &position) {
                    Ok(context) => context,
                    Err(message) => {
                        publish_query_failed(out, &request, id, &message)?;
                        continue;
                    }
                };
                let is_member_context = member_context.is_some();
                let members = match serde_json::to_value(member_context.unwrap_or_default()) {
                    Ok(Value::Array(members)) => members,
                    Ok(_) => unreachable!("a symbol list serializes as an array"),
                    Err(error) => {
                        publish_request_failed(
                            out,
                            &request,
                            id,
                            &format!("cannot encode members: {error}"),
                        )?;
                        continue;
                    }
                };
                // Away from a dot, the compiler already knows what belongs
                // here (a cursor is a hole) so what would fit sorts first.
                let ranked = if is_member_context {
                    Vec::new()
                } else {
                    match fitting(&request, &service, &position) {
                        Ok(ranked) => ranked,
                        Err(message) => {
                            publish_request_failed(out, &request, id, &message)?;
                            continue;
                        }
                    }
                };
                let symbols = if is_member_context {
                    members
                } else {
                    match at(&request, &service, &position, "symbols") {
                        Ok(value) => match value.as_array() {
                            Some(symbols) => symbols.clone(),
                            None => {
                                publish_request_failed(
                                    out,
                                    &request,
                                    id,
                                    "symbols query returned no array",
                                )?;
                                continue;
                            }
                        },
                        Err(message) => {
                            publish_request_failed(out, &request, id, &message)?;
                            continue;
                        }
                    }
                };
                match completion_items(&symbols, &ranked, client_capabilities) {
                    Ok(items) => {
                        publish_reply(
                            out,
                            &request,
                            id,
                            json!({ "isIncomplete": false, "items": items }),
                        )?;
                    }
                    Err(message) => publish_request_failed(out, &request, id, &message)?,
                }
            }
            "textDocument/codeAction" => {
                if !client_capabilities.code_action_literals {
                    publish_reply(out, &request, id, json!([]))?;
                    continue;
                }
                // A `MachineApplicable` fix-it is a code action: this is how
                // `wzi fix`'s repairs reach the editor.
                match code_actions(&service, &document_uris, &params) {
                    Ok(actions) => publish_reply(out, &request, id, json!(actions))?,
                    Err(message) => publish_invalid_params(out, &request, id, &message)?,
                }
            }
            "textDocument/formatting" => {
                let path = match document(&params) {
                    Ok((_, path)) => path,
                    Err(message) => {
                        publish_invalid_params(out, &request, id, &message)?;
                        continue;
                    }
                };
                match service.read_with_request(&request, "format", &json!({ "file": &path }), &[])
                {
                    Ok(value) => match formatted_edit(&service, &path, &value) {
                        Ok(Some(edit)) => publish_reply(out, &request, id, json!([edit]))?,
                        Ok(None) => publish_reply(out, &request, id, Value::Null)?,
                        Err(message) => publish_request_failed(out, &request, id, &message)?,
                    },
                    Err(message) => publish_request_failed(out, &request, id, &message)?,
                }
            }
            _ => {
                if let Some(id) = id {
                    error(out, id, -32601, &format!("no method `{method}`"))?;
                }
            }
        }
    }
}

fn hover_text(value: &Value) -> Result<String, String> {
    let what = value
        .get("what")
        .and_then(Value::as_str)
        .ok_or("hover query returned no subject")?;
    let ty = match value.get("ty") {
        Some(Value::Null) => "",
        Some(Value::String(ty)) => ty,
        _ => return Err("hover query returned an invalid type".to_string()),
    };
    let mut text = if ty.is_empty() {
        what.to_string()
    } else {
        format!("{what}: {ty}")
    };
    let effects = value
        .get("effects")
        .and_then(Value::as_array)
        .ok_or("hover query returned no effects array")?;
    if effects.iter().any(|effect| !effect.is_string()) {
        return Err("hover query returned a non-string effect".to_string());
    }
    if !effects.is_empty() {
        let effects = effects
            .iter()
            .map(|effect| effect.as_str().expect("validated effect"))
            .collect::<Vec<_>>();
        text.push_str(&format!("\n\nuses {}", effects.join(", ")));
    }
    let docs = value
        .get("docs")
        .and_then(Value::as_str)
        .ok_or("hover query returned no documentation string")?;
    if !docs.is_empty() {
        text.push_str(&format!("\n\n---\n\n{docs}"));
    }
    Ok(text)
}

fn definition_location(
    service: &Service,
    document_uris: &HashMap<String, String>,
    value: &Value,
) -> Result<Value, String> {
    let file = value
        .get("file")
        .and_then(Value::as_str)
        .ok_or("definition query returned no file")?;
    Ok(json!({
        "uri": uri_for(file, document_uris),
        "range": wide_range(service.view(), file, value)?,
    }))
}

fn completion_items(
    symbols: &[Value],
    ranked: &[String],
    capabilities: ClientCapabilities,
) -> Result<Vec<Value>, String> {
    let mut items = Vec::with_capacity(symbols.len());
    for (index, symbol) in symbols.iter().enumerate() {
        let name = symbol
            .get("name")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("symbol {index} has no name"))?;
        let kind = symbol
            .get("kind")
            .and_then(Value::as_str)
            .and_then(|kind| completion_kind(kind, capabilities))
            .ok_or_else(|| format!("symbol `{name}` has an invalid kind"))?;
        let detail = match symbol.get("ty") {
            Some(Value::Null) => None,
            Some(Value::String(ty)) => Some(ty),
            _ => return Err(format!("symbol `{name}` has an invalid type")),
        };
        let rank = ranked.iter().position(|fit| fit == name);
        let mut item = json!({
            "label": name,
            "kind": kind,
            "sortText": format!("{:03}{name}", rank.unwrap_or(500)),
        });
        if let Some(detail) = detail {
            item["detail"] = json!(detail);
        }
        if rank == Some(0) && capabilities.completion_preselect {
            item["preselect"] = json!(true);
        }
        items.push(item);
    }
    Ok(items)
}

/// Every machine-applicable fix on a diagnostic overlapping the request's
/// range, as a workspace edit the editor can apply.
fn code_actions(
    service: &Service,
    document_uris: &HashMap<String, String>,
    params: &Value,
) -> Result<Vec<Value>, String> {
    let (_, path) = document(params)?;
    let context = params
        .get("context")
        .and_then(Value::as_object)
        .ok_or("code action needs a context object")?;
    if !context.get("diagnostics").is_some_and(Value::is_array) {
        return Err("code action context needs a diagnostics array".to_string());
    }
    if let Some(trigger) = context.get("triggerKind")
        && !matches!(trigger.as_u64(), Some(1 | 2))
    {
        return Err("code action triggerKind must be 1 or 2".to_string());
    }
    if let Some(only) = context.get("only") {
        let only = only
            .as_array()
            .ok_or("code action context.only must be an array")?;
        if only.iter().any(|kind| !kind.is_string()) {
            return Err("code action context.only must contain strings".to_string());
        }
        if !only.iter().any(|kind| {
            kind.as_str().is_some_and(|kind| {
                kind.is_empty() || kind == "quickfix" || "quickfix".starts_with(&format!("{kind}."))
            })
        }) {
            return Ok(Vec::new());
        }
    }
    let Some(session) = service.session_of(&path) else {
        return Ok(Vec::new());
    };
    let start_line = u32_at(params, "/range/start/line", "range.start.line")?;
    let start_character = u32_at(params, "/range/start/character", "range.start.character")?;
    let end_line = u32_at(params, "/range/end/line", "range.end.line")?;
    let end_character = u32_at(params, "/range/end/character", "range.end.character")?;
    let start = session
        .offset_of_utf16(&path, start_line, start_character)
        .ok_or("range.start is outside the document")?;
    let end = session
        .offset_of_utf16(&path, end_line, end_character)
        .ok_or("range.end is outside the document")?;
    if start > end {
        return Err("range start must not follow range end".to_string());
    }

    let mut actions = Vec::new();
    for entry in session.diagnostics() {
        if !wizc::project::same_file(&entry.file, &path)
            || entry.diagnostic.span.end < start
            || entry.diagnostic.span.start > end
        {
            continue;
        }
        for fix in &entry.diagnostic.fixits {
            if fix.edits.is_empty()
                || fix.applicability != wizc::diagnostics::Applicability::MachineApplicable
            {
                continue;
            }
            let mut edits = Vec::with_capacity(fix.edits.len());
            for edit in &fix.edits {
                let start = session
                    .at_utf16(&path, edit.span.start)
                    .ok_or("a fix-it starts outside its source")?;
                let end = session
                    .at_utf16(&path, edit.span.end)
                    .ok_or("a fix-it ends outside its source")?;
                edits.push(json!({
                    "range": {
                        "start": { "line": start.line, "character": start.column },
                        "end": { "line": end.line, "character": end.column },
                    },
                    "newText": edit.replacement,
                }));
            }
            actions.push(json!({
                "title": fix.message,
                "kind": "quickfix",
                "diagnostics": [{
                    "range": wide_span(session.view(), &path, entry.diagnostic.span)?,
                    "code": entry.diagnostic.code,
                    "message": entry.diagnostic.message,
                }],
                "edit": { "changes": { uri_for(&path, document_uris): edits } },
            }));
        }
    }
    Ok(actions)
}

/// The whole document, as the range a full-file edit replaces.
fn whole_file(service: &Service, path: &str) -> Option<Value> {
    let session = service.session_of(path)?;
    let source = session.source(path)?;
    let end = session.at_utf16(path, u32::try_from(source.len()).ok()?)?;
    Some(json!({
        "start": { "line": 0, "character": 0 },
        "end": { "line": end.line, "character": end.column },
    }))
}

fn formatted_edit(service: &Service, path: &str, value: &Value) -> Result<Option<Value>, String> {
    match (value.get("text"), value.get("diagnostics")) {
        (Some(Value::String(text)), None) => {
            let range = whole_file(service, path)
                .ok_or("the formatted document has no representable full range")?;
            Ok(Some(json!({ "range": range, "newText": text })))
        }
        (None, Some(Value::Array(_))) => Ok(None),
        _ => Err("format query returned an invalid result".to_string()),
    }
}

/// Runs a positional query, converting the editor's UTF-16 column first.
/// The names that would fit at a position, best first.
///
/// `fits` ranks by what already has the type and then by what would have it
/// after a call, and drops anything the enclosing `uses` clause would not
/// allow, so completion inherits all three for nothing.
fn fitting(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<Vec<String>, QueryError> {
    let hole = at(request, service, position, "fits")?;
    if hole.is_null() {
        return Ok(Vec::new());
    }
    let fits = hole
        .get("fits")
        .and_then(Value::as_array)
        .ok_or("fits query returned no fits array")?;
    let mut ranked = Vec::with_capacity(fits.len());
    for (index, fit) in fits.iter().enumerate() {
        let text = fit
            .get("text")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("fit {index} has no text"))?;
        ranked.push(text.split('(').next().unwrap_or(text).to_string());
    }
    Ok(ranked)
}

struct LspPosition {
    path: String,
    line: u32,
    character: u32,
}

fn lsp_position(params: &Value) -> Result<LspPosition, String> {
    let (_, path) = document(params)?;
    Ok(LspPosition {
        path,
        line: u32_at(params, "/position/line", "position.line")?,
        character: u32_at(params, "/position/character", "position.character")?,
    })
}

fn at(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
    method: &str,
) -> Result<Value, QueryError> {
    request.poll()?;
    // An editor counts a column in UTF-16 code units and the query service
    // counts it in characters, so the offset is what the two agree on.
    let column = query_column(service, position)?;
    service.read_with_request(
        request,
        method,
        &json!({ "file": position.path, "line": position.line, "column": column }),
        &[],
    )
}

fn member_context(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<Option<Vec<wizc::api::Symbol>>, QueryError> {
    request.poll()?;
    let offset = query_offset(service, position)?;
    service.member_context_with_request(request, &position.path, offset)
}

fn query_column(service: &Service, position: &LspPosition) -> Result<u32, String> {
    let offset = query_offset(service, position)?;
    let Some(session) = service.session_of(&position.path) else {
        return Ok(position.character);
    };
    session
        .at(&position.path, offset)
        .map(|at| at.column)
        .ok_or_else(|| "position does not fall in the document".to_string())
}

fn query_offset(service: &Service, position: &LspPosition) -> Result<u32, String> {
    let Some(session) = service.session_of(&position.path) else {
        return Ok(position.character);
    };
    session
        .offset_of_utf16(&position.path, position.line, position.character)
        .ok_or_else(|| "position does not fall on a UTF-16 boundary in the document".to_string())
}

fn rename_at(
    request: &CompilerRequest,
    service: &Service,
    params: &Value,
) -> Result<Value, QueryError> {
    request.poll()?;
    let position = lsp_position(params)?;
    let new_name = params
        .get("newName")
        .and_then(Value::as_str)
        .ok_or("rename needs `newName`")?;
    let column = query_column(service, &position)?;
    service.read_with_request(
        request,
        "rename",
        &json!({
            "file": position.path,
            "line": position.line,
            "column": column,
            "new_name": new_name,
        }),
        &[],
    )
}

fn workspace_edit(
    service: &Service,
    versions: &HashMap<String, i64>,
    document_uris: &HashMap<String, String>,
    capabilities: ClientCapabilities,
    change: &Value,
) -> Result<Value, String> {
    let edit_groups = change
        .get("edits")
        .and_then(Value::as_array)
        .ok_or("rename query returned no edits array")?;
    let renames = change
        .get("renames")
        .and_then(Value::as_array)
        .ok_or("rename query returned no renames array")?;
    if !renames.is_empty() && !capabilities.rename_files {
        return Err("the client does not support file-renaming workspace edits".to_string());
    }
    let mut document_changes = Vec::new();
    let mut changes = serde_json::Map::new();
    let mut seen_edit_files = HashSet::new();
    for (group_index, file_edits) in edit_groups.iter().enumerate() {
        let file = file_edits
            .get("file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("rename edit group {group_index} has no file"))?;
        if !seen_edit_files.insert(version_key(file)) {
            return Err(format!(
                "rename query returned more than one edit group for `{file}`"
            ));
        }
        let revision = file_edits
            .get("revision")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("rename edit group for `{file}` has no revision"))?;
        let session = service
            .session_of(file)
            .ok_or_else(|| format!("rename edit group refers to unknown file `{file}`"))?;
        let current_revision = session
            .revision(file)
            .ok_or_else(|| format!("rename edit group refers to unknown file `{file}`"))?;
        if revision != current_revision {
            return Err(format!(
                "rename edit group for `{file}` has stale revision {revision}; current revision is {current_revision}"
            ));
        }
        let raw_edits = file_edits
            .get("edits")
            .and_then(Value::as_array)
            .ok_or_else(|| format!("rename edit group for `{file}` has no edits array"))?;
        let mut edits = Vec::with_capacity(raw_edits.len());
        let mut spans = Vec::with_capacity(raw_edits.len());
        for (edit_index, edit) in raw_edits.iter().enumerate() {
            let replacement = edit
                .get("replacement")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    format!("rename edit {edit_index} for `{file}` has no replacement")
                })?;
            let span = rename_span(edit)
                .map_err(|message| format!("rename edit {edit_index} for `{file}` {message}"))?;
            if spans.iter().any(|previous: &wizc::span::Span| {
                span.start < previous.end && previous.start < span.end
                    || span.start == span.end
                        && previous.start == previous.end
                        && span.start == previous.start
            }) {
                return Err(format!(
                    "rename edits for `{file}` overlap at byte span {}..{}",
                    span.start, span.end
                ));
            }
            spans.push(span);
            let start = session.at_utf16(file, span.start).ok_or_else(|| {
                format!("rename edit {edit_index} for `{file}` starts outside the source")
            })?;
            let end = session.at_utf16(file, span.end).ok_or_else(|| {
                format!("rename edit {edit_index} for `{file}` ends outside the source")
            })?;
            edits.push(json!({
                "range": {
                    "start": { "line": start.line, "character": start.column },
                    "end": { "line": end.line, "character": end.column },
                },
                "newText": replacement,
            }));
        }
        let uri = uri_for(file, document_uris);
        if capabilities.document_changes {
            document_changes.push(json!({
                "textDocument": {
                    "uri": uri,
                    "version": versions.get(&version_key(file)),
                },
                "edits": edits,
            }));
        } else {
            changes
                .entry(uri)
                .or_insert_with(|| json!([]))
                .as_array_mut()
                .expect("workspace edit array")
                .extend(edits);
        }
    }
    let mut seen_renames = HashSet::new();
    for (rename_index, rename) in renames.iter().enumerate() {
        let old_file = rename
            .get("old_file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("file rename {rename_index} has no old file"))?;
        let new_file = rename
            .get("new_file")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("file rename {rename_index} has no new file"))?;
        if !seen_renames.insert(version_key(old_file)) {
            return Err(format!(
                "rename query returned more than one file operation for `{old_file}`"
            ));
        }
        let revision = rename
            .get("revision")
            .and_then(Value::as_u64)
            .ok_or_else(|| format!("file rename for `{old_file}` has no revision"))?;
        let session = service
            .session_of(old_file)
            .ok_or_else(|| format!("file rename refers to unknown file `{old_file}`"))?;
        let current_revision = session
            .revision(old_file)
            .ok_or_else(|| format!("file rename refers to unknown file `{old_file}`"))?;
        if revision != current_revision {
            return Err(format!(
                "file rename for `{old_file}` has stale revision {revision}; current revision is {current_revision}"
            ));
        }
        document_changes.push(json!({
            "kind": "rename",
            "oldUri": uri_for(old_file, document_uris),
            "newUri": to_uri(new_file),
        }));
    }
    if capabilities.document_changes {
        Ok(json!({ "documentChanges": document_changes }))
    } else {
        Ok(json!({ "changes": changes }))
    }
}

fn rename_span(edit: &Value) -> Result<wizc::span::Span, &'static str> {
    byte_span(edit)
}

fn byte_span(value: &Value) -> Result<wizc::span::Span, &'static str> {
    let span = value
        .get("span")
        .and_then(Value::as_object)
        .ok_or("has no byte span")?;
    let start = span
        .get("start")
        .and_then(Value::as_u64)
        .and_then(|offset| u32::try_from(offset).ok())
        .ok_or("has an invalid span start")?;
    let end = span
        .get("end")
        .and_then(Value::as_u64)
        .and_then(|offset| u32::try_from(offset).ok())
        .ok_or("has an invalid span end")?;
    if end < start {
        return Err("has a reversed byte span");
    }
    Ok(wizc::span::Span::new(start, end))
}

enum DocumentChange<'a> {
    Open { file: &'a str, source: &'a str },
    Close { file: &'a str },
    Unchanged,
}

struct PreparedDocuments {
    document_uris: HashMap<String, String>,
    versions: HashMap<String, i64>,
    published_uris: HashMap<String, String>,
    bodies: Vec<String>,
}

impl PreparedDocuments {
    fn commit(
        self,
        out: &mut dyn Write,
        document_uris: &mut HashMap<String, String>,
        versions: &mut HashMap<String, i64>,
        published_uris: &mut HashMap<String, String>,
    ) -> std::io::Result<()> {
        *document_uris = self.document_uris;
        *versions = self.versions;
        *published_uris = self.published_uris;
        for body in self.bodies {
            write_prepared_message(out, &body)?;
        }
        Ok(())
    }
}

fn prepare_documents(
    request: &CompilerRequest,
    service: &mut Service,
    change: DocumentChange<'_>,
    document_uris: HashMap<String, String>,
    versions: HashMap<String, i64>,
    published_uris: &HashMap<String, String>,
) -> Result<PreparedDocuments, QueryError> {
    let prepare = |view: WorkspaceView<'_>| {
        prepare_publications(request, view, document_uris, versions, published_uris)
    };
    match change {
        DocumentChange::Open { file, source } => {
            let source = request.copy_text(source)?;
            service.open_buffer_view_prepared_with_request(request, file, source, prepare)
        }
        DocumentChange::Close { file } => {
            service.close_view_prepared_with_request(request, file, prepare)
        }
        DocumentChange::Unchanged => {
            let prepared = prepare(service.view())?;
            request.try_publish()?;
            Ok(prepared)
        }
    }
}

fn prepare_publications(
    request: &CompilerRequest,
    view: WorkspaceView<'_>,
    document_uris: HashMap<String, String>,
    versions: HashMap<String, i64>,
    published_uris: &HashMap<String, String>,
) -> Result<PreparedDocuments, QueryError> {
    request.poll()?;
    let found = view.diagnostics(request)?;
    let publications = diagnostic_publications(request, view, &document_uris, &versions, &found)?;
    let mut next_uris = HashMap::with_capacity(publications.len());
    for (key, params) in &publications {
        let uri = params
            .get("uri")
            .and_then(Value::as_str)
            .ok_or("a diagnostic publication has no URI")?;
        if next_uris.insert(key.clone(), uri.to_string()).is_some() {
            return Err("a file has more than one diagnostic publication".into());
        }
    }
    let mut stale_uris: Vec<_> = published_uris
        .iter()
        .filter(|(key, uri)| next_uris.get(*key) != Some(*uri))
        .map(|(_, uri)| uri.clone())
        .collect();
    stale_uris.sort();
    let mut bodies = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(
        &mut bodies,
        &mut capacity,
        stale_uris.len() + publications.len(),
    )?;
    for uri in stale_uris {
        bodies.push(request.prepare_json(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": { "uri": uri, "diagnostics": [] },
        }))?);
    }
    for (_, params) in publications {
        bodies.push(request.prepare_json(&json!({
            "jsonrpc": "2.0",
            "method": "textDocument/publishDiagnostics",
            "params": params,
        }))?);
    }
    Ok(PreparedDocuments {
        document_uris,
        versions,
        published_uris: next_uris,
        bodies,
    })
}

fn publish(
    request: &CompilerRequest,
    service: &mut Service,
    out: &mut dyn Write,
    document_uris: &mut HashMap<String, String>,
    versions: &mut HashMap<String, i64>,
    published_uris: &mut HashMap<String, String>,
) -> std::io::Result<bool> {
    match prepare_documents(
        request,
        service,
        DocumentChange::Unchanged,
        document_uris.clone(),
        versions.clone(),
        published_uris,
    ) {
        Ok(prepared) => {
            prepared.commit(out, document_uris, versions, published_uris)?;
            Ok(true)
        }
        Err(message) => {
            show_error(out, &format!("diagnostics were not published: {message}"))?;
            Ok(false)
        }
    }
}

fn diagnostic_publications(
    request: &CompilerRequest,
    view: WorkspaceView<'_>,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    diagnostics: &[FileDiagnostic],
) -> Result<Vec<(String, Value)>, QueryError> {
    request.poll()?;
    let mut by_file: HashMap<String, Vec<Value>> = HashMap::new();
    let mut positions_by_spelling: HashMap<&str, SourcePositions<'_>> = HashMap::new();
    for (index, diagnostic) in diagnostics.iter().enumerate() {
        request.poll()?;
        let file = &diagnostic.file;
        let key = wizc::project::file_key_with_request(request, file)?;
        let positions = match positions_by_spelling.entry(file) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                let positions = view
                    .positions_with_request(request, file)?
                    .ok_or_else(|| format!("diagnostic {index} refers to unknown file `{file}`"))?;
                entry.insert(positions)
            }
        };
        let severity = match diagnostic.diagnostic.severity {
            Severity::Error => 1,
            Severity::Warning => 2,
        };
        let (start, end) = positions.utf16_span(diagnostic.diagnostic.span)?;
        by_file.entry(key).or_default().push(json!({
            "range": {
                "start": { "line": start.line, "character": start.column },
                "end": { "line": end.line, "character": end.column },
            },
            "severity": severity,
            "code": diagnostic.diagnostic.code,
            "source": "wzi",
            "message": diagnostic.diagnostic.message,
        }));
    }

    // One notification per file, including the clean ones: an editor clears a
    // file's squiggles only when it is told the file has none.
    let mut files: Vec<String> = Vec::new();
    let mut seen = HashSet::new();
    for session in view.sessions() {
        for path in session.files_with_request(request)? {
            if seen.insert(wizc::project::file_key_with_request(request, &path)?) {
                files.push(path);
            }
        }
    }
    let mut publications = Vec::with_capacity(files.len());
    for file in files {
        let key = wizc::project::file_key_with_request(request, &file)?;
        let mine = by_file.remove(&key).unwrap_or_default();
        let uri = document_uris
            .get(&key)
            .cloned()
            .unwrap_or_else(|| to_uri(&file));
        let mut params = json!({ "uri": uri, "diagnostics": mine });
        if let Some(version) = versions.get(&key) {
            params["version"] = json!(version);
        }
        publications.push((key, params));
    }
    if let Some(unowned) = by_file.keys().next() {
        return Err(format!("a diagnostic refers to unknown file `{unowned}`").into());
    }
    request.poll()?;
    Ok(publications)
}

fn completion_kind(kind: &str, capabilities: ClientCapabilities) -> Option<u32> {
    let (exact, fallback) = match kind {
        "function" | "builtin" => (3, 3),
        "constant" => (21, 12),
        "struct" => (22, 7),
        "enum" => (13, 13),
        "variant" => (20, 13),
        "module" => (9, 9),
        "binding" | "parameter" => (6, 6),
        _ => return None,
    };
    Some(if capabilities.supports_completion_kind(exact) {
        exact
    } else {
        fallback
    })
}

/// A range whose columns are UTF-16 code units, as LSP counts them.
fn wide_range(view: WorkspaceView<'_>, file: &str, value: &Value) -> Result<Value, String> {
    let span = byte_span(value).map_err(str::to_string)?;
    let session = view
        .session_of(file)
        .ok_or_else(|| format!("refers to unknown file `{file}`"))?;
    wide_span(session, file, span)
}

fn wide_span(
    session: wizc::api::ProgramView<'_>,
    file: &str,
    span: wizc::span::Span,
) -> Result<Value, String> {
    if span.end < span.start {
        return Err("span end precedes its start".to_string());
    }
    let start = session
        .at_utf16(file, span.start)
        .ok_or("span start does not fall on a source boundary")?;
    let end = session
        .at_utf16(file, span.end)
        .ok_or("span end does not fall on a source boundary")?;
    Ok(json!({
        "start": { "line": start.line, "character": start.column },
        "end": { "line": end.line, "character": end.column },
    }))
}

struct MessageParts {
    id: Option<Value>,
    method: String,
    params: Value,
}

struct MessageError {
    id: Value,
    code: i32,
    message: &'static str,
}

/// Reads frames on their own thread so a `$/cancelRequest` reaches the request
/// being answered instead of waiting behind it. The thread ends with the
/// input; a server that leaves on `exit` leaves it blocked on stdin.
fn read_frames(
    mut input: impl BufRead + Send + 'static,
    cancellations: Arc<Cancellations>,
) -> std::io::Result<mpsc::Receiver<Frame>> {
    let (sender, receiver) = mpsc::channel();
    std::thread::Builder::new()
        .name("wzi-lsp-reader".into())
        .spawn(move || {
            loop {
                let frame = read_message(&mut input);
                let last = !matches!(frame, Frame::Message(_) | Frame::Malformed(_));
                if let Frame::Message(message) = &frame {
                    cancellations.observe(message);
                }
                if sender.send(frame).is_err() || last {
                    return;
                }
            }
        })?;
    Ok(receiver)
}

/// Cancellations, applied by the reader thread to the request the main loop is
/// answering or remembered for one it has not reached yet. A cancellation for
/// a request that already finished, or that never arrived, is ignored.
#[derive(Default)]
struct Cancellations {
    state: Mutex<CancellationState>,
}

#[derive(Default)]
struct CancellationState {
    /// Requests handed to the main loop and not begun, with whether a
    /// cancellation has already arrived for each.
    queued: HashMap<String, bool>,
    in_flight: Option<(String, CancellationHandle)>,
}

impl Cancellations {
    fn observe(&self, message: &Value) {
        let Ok(parts) = message_parts(message.clone()) else {
            return;
        };
        let cancel = {
            let mut state = self.state.lock().expect("cancellation state");
            if parts.method == "$/cancelRequest" {
                let Some(key) = parts.params.get("id").map(Value::to_string) else {
                    return;
                };
                match &state.in_flight {
                    Some((current, handle)) if *current == key => Some(handle.clone()),
                    _ => {
                        if let Some(cancelled) = state.queued.get_mut(&key) {
                            *cancelled = true;
                        }
                        None
                    }
                }
            } else {
                if let Some(id) = parts.id {
                    state.queued.insert(id.to_string(), false);
                }
                None
            }
        };
        // A handle names one compiler operation, so a cancellation that loses
        // the race with retirement reaches a finished operation, never the next.
        if let Some(handle) = cancel {
            handle.cancel();
        }
    }

    /// Takes a request out of the queue as the main loop reaches it and says
    /// whether a cancellation already arrived for it.
    fn dequeue(&self, id: &Value) -> bool {
        let mut state = self.state.lock().expect("cancellation state");
        state.queued.remove(&id.to_string()) == Some(true)
    }

    fn begin(&self, id: &Value, handle: CancellationHandle) -> InFlight<'_> {
        let mut state = self.state.lock().expect("cancellation state");
        state.in_flight = Some((id.to_string(), handle));
        InFlight {
            cancellations: self,
        }
    }
}

/// The request the main loop is answering; dropping it ends its cancellation
/// window.
struct InFlight<'a> {
    cancellations: &'a Cancellations,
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

fn notification_method(method: &str) -> bool {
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

fn request_method(method: &str) -> bool {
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

#[derive(Clone, Copy)]
struct ClientCapabilities {
    document_changes: bool,
    rename_files: bool,
    code_action_literals: bool,
    completion_preselect: bool,
    completion_kind_mask: u32,
}

impl Default for ClientCapabilities {
    fn default() -> Self {
        ClientCapabilities {
            document_changes: false,
            rename_files: false,
            code_action_literals: false,
            completion_preselect: false,
            completion_kind_mask: (1_u32 << 19) - 2,
        }
    }
}

impl ClientCapabilities {
    fn from_initialize(params: &Value) -> Result<ClientCapabilities, String> {
        if let Some(capabilities) = params.get("capabilities")
            && !capabilities.is_object()
        {
            return Err("capabilities must be an object".to_string());
        }
        if let Some(encodings) = params.pointer("/capabilities/general/positionEncodings") {
            let encodings = encodings
                .as_array()
                .ok_or("general.positionEncodings must be an array")?;
            if encodings.iter().any(|encoding| !encoding.is_string()) {
                return Err("general.positionEncodings must contain strings".to_string());
            }
            if !encodings.iter().any(|encoding| encoding == "utf-16") {
                return Err("the client must support UTF-16 positions".to_string());
            }
        }
        let document_changes =
            match params.pointer("/capabilities/workspace/workspaceEdit/documentChanges") {
                Some(value) => value
                    .as_bool()
                    .ok_or("workspaceEdit.documentChanges must be boolean")?,
                None => false,
            };
        let rename_files = match params
            .pointer("/capabilities/workspace/workspaceEdit/resourceOperations")
        {
            Some(value) => {
                let operations = value
                    .as_array()
                    .ok_or("workspaceEdit.resourceOperations must be an array")?;
                if operations.iter().any(|operation| !operation.is_string()) {
                    return Err("workspaceEdit.resourceOperations must contain strings".to_string());
                }
                operations.iter().any(|operation| operation == "rename")
            }
            None => false,
        };
        let code_action_literals = match params.pointer("/capabilities/textDocument/codeAction") {
            Some(value) => {
                let code_action = value
                    .as_object()
                    .ok_or("textDocument.codeAction must be an object")?;
                match code_action.get("codeActionLiteralSupport") {
                    Some(value) => {
                        let support = value
                            .as_object()
                            .ok_or("codeActionLiteralSupport must be an object")?;
                        let kinds = support
                            .get("codeActionKind")
                            .and_then(Value::as_object)
                            .and_then(|kind| kind.get("valueSet"))
                            .and_then(Value::as_array)
                            .ok_or(
                                "codeActionLiteralSupport.codeActionKind.valueSet must be an array",
                            )?;
                        if kinds.iter().any(|kind| !kind.is_string()) {
                            return Err(
                                    "codeActionLiteralSupport.codeActionKind.valueSet must contain strings"
                                        .to_string(),
                                );
                        }
                        true
                    }
                    None => false,
                }
            }
            None => false,
        };
        let completion_preselect = match params
            .pointer("/capabilities/textDocument/completion/completionItem/preselectSupport")
        {
            Some(value) => value
                .as_bool()
                .ok_or("completionItem.preselectSupport must be boolean")?,
            None => false,
        };
        let completion_kind_mask = match params
            .pointer("/capabilities/textDocument/completion/completionItemKind/valueSet")
        {
            Some(value) => {
                let kinds = value
                    .as_array()
                    .ok_or("completionItemKind.valueSet must be an array")?;
                let mut mask = 0_u32;
                for kind in kinds {
                    let kind = kind
                        .as_u64()
                        .filter(|kind| *kind <= i32::MAX as u64)
                        .ok_or("completionItemKind.valueSet must contain LSP unsigned integers")?;
                    if (1..=25).contains(&kind) {
                        mask |= 1_u32 << kind;
                    }
                }
                mask
            }
            None => ClientCapabilities::default().completion_kind_mask,
        };
        Ok(ClientCapabilities {
            document_changes,
            rename_files: document_changes && rename_files,
            code_action_literals,
            completion_preselect,
            completion_kind_mask,
        })
    }

    fn supports_completion_kind(self, kind: u32) -> bool {
        self.completion_kind_mask & (1_u32 << kind) != 0
    }
}

fn message_parts(message: Value) -> Result<MessageParts, MessageError> {
    let Value::Object(mut object) = message else {
        return Err(MessageError {
            id: Value::Null,
            code: -32600,
            message: "an LSP message must be an object",
        });
    };
    let id = object.remove("id");
    if id.as_ref().is_some_and(|id| {
        !id.is_string()
            && !id
                .as_i64()
                .and_then(|number| i32::try_from(number).ok())
                .is_some()
    }) {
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

fn document_uri(params: &Value) -> Option<String> {
    params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .map(str::to_string)
}

fn document(params: &Value) -> Result<(String, String), String> {
    let uri = document_uri(params).ok_or("request needs textDocument.uri")?;
    let path = from_uri(&uri)?;
    Ok((uri, path))
}

fn document_version(params: &Value) -> Result<i64, String> {
    let version = params
        .pointer("/textDocument/version")
        .and_then(Value::as_i64)
        .ok_or("textDocument.version must be a signed 32-bit integer")?;
    i32::try_from(version)
        .map(i64::from)
        .map_err(|_| "textDocument.version must be a signed 32-bit integer".to_string())
}

fn version_key(path: &str) -> String {
    wizc::project::file_key(path)
}

fn u32_at(params: &Value, pointer: &str, name: &str) -> Result<u32, String> {
    let value = params
        .pointer(pointer)
        .ok_or_else(|| format!("request needs {name}"))?;
    let number = value
        .as_u64()
        .ok_or_else(|| format!("{name} must be an unsigned integer"))?;
    u32::try_from(number).map_err(|_| format!("{name} is too large"))
}

fn uri_for(path: &str, document_uris: &HashMap<String, String>) -> String {
    document_uris
        .get(&version_key(path))
        .cloned()
        .unwrap_or_else(|| to_uri(path))
}

fn root_path(params: &Value) -> Result<Option<String>, String> {
    if let Some(value) = params.get("rootUri")
        && !value.is_null()
    {
        let uri = value.as_str().ok_or("rootUri must be a URI or null")?;
        return from_uri(uri).map(Some);
    }
    if let Some(value) = params.pointer("/workspaceFolders/0/uri") {
        let uri = value
            .as_str()
            .ok_or("workspace folder URI must be a string")?;
        return from_uri(uri).map(Some);
    }
    match params.get("rootPath") {
        Some(value) if !value.is_null() => value
            .as_str()
            .map(|path| Some(path.to_string()))
            .ok_or_else(|| "rootPath must be a path or null".to_string()),
        _ => Ok(None),
    }
}

/// `file:///C:/a/b.wzi` is a Windows path; `file:///home/u/b.wzi` is not.
fn from_uri(uri: &str) -> Result<String, String> {
    if wizc::project::is_virtual_uri(uri) {
        return Ok(uri.to_string());
    }
    let (scheme, hierarchy) = uri.split_once(':').ok_or("document URI needs a scheme")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return Err("document URI has an invalid scheme".to_string());
    }
    if hierarchy.contains(['?', '#']) {
        return Err("file URI must not have a query or fragment".to_string());
    }
    if hierarchy.contains('\\') {
        return Err("file URI path must use forward slashes".to_string());
    }

    let decoded = if let Some(authority_and_path) = hierarchy.strip_prefix("//") {
        let Some(slash) = authority_and_path.find('/') else {
            return Err("file URI needs an absolute path".to_string());
        };
        let authority = percent_decode(&authority_and_path[..slash])?;
        let path = &authority_and_path[slash..];
        let path = percent_decode_path(path)?;
        if authority.is_empty() || authority.eq_ignore_ascii_case("localhost") {
            path
        } else {
            if authority.chars().any(|character| {
                character.is_control()
                    || character.is_whitespace()
                    || matches!(character, '/' | '\\' | '@' | '?' | '#')
            }) {
                return Err("file URI has an invalid authority".to_string());
            }
            if !cfg!(windows) {
                return Err("non-local file URI cannot be mapped on this platform".to_string());
            }
            format!("//{authority}{path}")
        }
    } else if hierarchy.starts_with('/') {
        percent_decode_path(hierarchy)?
    } else {
        return Err("file URI needs an absolute path".to_string());
    };
    if decoded.contains('\0') {
        return Err("file URI path contains a null byte".to_string());
    }
    // A drive letter means the leading slash is part of the URI, not the path.
    Ok(match decoded.strip_prefix('/') {
        Some(rest)
            if cfg!(windows)
                && rest.len() > 1
                && rest.as_bytes()[0].is_ascii_alphabetic()
                && rest.as_bytes()[1] == b':' =>
        {
            rest.to_string()
        }
        _ => decoded,
    })
}

fn to_uri(path: &str) -> String {
    if path
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
        || wizc::project::is_virtual_uri(path)
    {
        return path.to_string();
    }
    let path = if cfg!(windows) {
        path.replace('\\', "/")
    } else {
        path.to_string()
    };
    let slashed = percent_encode(&path);
    if cfg!(windows)
        && let Some(unc) = slashed.strip_prefix("//")
    {
        return format!("file://{unc}");
    }
    if slashed.starts_with('/') {
        format!("file://{slashed}")
    } else {
        format!("file:///{slashed}")
    }
}

fn percent_decode(text: &str) -> Result<String, String> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let Some(hex) = bytes.get(i + 1..i + 3) else {
                return Err("file URI has an incomplete percent escape".to_string());
            };
            let hex = std::str::from_utf8(hex)
                .map_err(|_| "file URI has an invalid percent escape".to_string())?;
            let byte = u8::from_str_radix(hex, 16)
                .map_err(|_| "file URI has an invalid percent escape".to_string())?;
            out.push(byte);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).map_err(|_| "file URI contains invalid UTF-8".to_string())
}

fn percent_decode_path(path: &str) -> Result<String, String> {
    let mut decoded = String::with_capacity(path.len());
    for (index, segment) in path.split('/').enumerate() {
        if index > 0 {
            decoded.push('/');
        }
        let segment = percent_decode(segment)?;
        if segment.contains('/') || cfg!(windows) && segment.contains('\\') {
            return Err("file URI has an encoded path separator".to_string());
        }
        decoded.push_str(&segment);
    }
    Ok(decoded)
}

fn percent_encode(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for byte in text.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

// ---- the wire ----

enum Frame {
    Message(Value),
    Eof,
    Malformed(String),
    Unrecoverable(String),
    Io(std::io::Error),
}

fn read_message(input: &mut dyn BufRead) -> Frame {
    read_message_with_limits(
        input,
        MAX_MESSAGE_BYTES,
        MAX_HEADER_LINE_BYTES,
        MAX_HEADER_BYTES,
    )
}

fn read_message_with_limits(
    input: &mut dyn BufRead,
    message_limit: usize,
    header_line_limit: usize,
    header_block_limit: usize,
) -> Frame {
    let mut length = None::<u64>;
    let mut saw_length = false;
    let mut saw_content_type = false;
    let mut ambiguous_length = false;
    let mut malformed = None;
    let mut header_bytes = 0usize;
    let mut saw_header = false;
    loop {
        let (line, ending) =
            match crate::wire::read_line_with_limit_and_ending(input, header_line_limit) {
                Ok(DetailedLine::Bytes(line, ending)) => (line, ending),
                Ok(DetailedLine::Eof) if !saw_header => return Frame::Eof,
                Ok(DetailedLine::Eof) => {
                    return Frame::Malformed(
                        "the LSP headers have no terminating blank line".into(),
                    );
                }
                Ok(DetailedLine::TooLong) => {
                    return Frame::Unrecoverable(format!(
                        "an LSP header exceeds the {header_line_limit}-byte limit"
                    ));
                }
                Err(error) => return Frame::Io(error),
            };
        saw_header = true;
        if ending != LineEnding::CrLf {
            malformed.get_or_insert_with(|| "every LSP header line must end with CRLF".to_string());
        }
        header_bytes = header_bytes.saturating_add(line.len() + ending.byte_len());
        if header_bytes > header_block_limit {
            malformed.get_or_insert_with(|| {
                format!("LSP headers exceed the {header_block_limit}-byte limit")
            });
        }
        if header_bytes > MAX_HEADER_BYTES {
            return Frame::Unrecoverable(format!(
                "LSP headers exceed the {MAX_HEADER_BYTES}-byte transport limit"
            ));
        }
        if line.is_empty() {
            break;
        }
        if !line.is_ascii() {
            malformed.get_or_insert_with(|| "an LSP header is not ASCII".to_string());
            continue;
        }
        let line = std::str::from_utf8(&line).expect("ASCII is UTF-8");
        let Some((name, value)) = line.split_once(':') else {
            malformed.get_or_insert_with(|| "an LSP header needs a `:` separator".to_string());
            continue;
        };
        if name.eq_ignore_ascii_case("Content-Length") {
            let value = value.trim();
            let parsed = (!value.is_empty() && value.bytes().all(|byte| byte.is_ascii_digit()))
                .then(|| value.parse::<u64>().ok())
                .flatten();
            if saw_length {
                ambiguous_length |= parsed != length;
                malformed.get_or_insert_with(|| {
                    "an LSP message has more than one Content-Length header".to_string()
                });
            } else {
                saw_length = true;
                length = parsed;
                if parsed.is_none() {
                    malformed.get_or_insert_with(|| {
                        "the LSP Content-Length is not an unsigned decimal integer".to_string()
                    });
                }
            }
        } else if name.eq_ignore_ascii_case("Content-Type") {
            if saw_content_type {
                malformed.get_or_insert_with(|| {
                    "an LSP message has more than one Content-Type header".to_string()
                });
            } else {
                saw_content_type = true;
                if let Err(message) = validate_content_type(value.trim()) {
                    malformed.get_or_insert(message);
                }
            }
        }
    }
    if ambiguous_length {
        return Frame::Unrecoverable(
            "conflicting Content-Length headers make the frame boundary ambiguous".to_string(),
        );
    }
    let Some(length) = length else {
        return Frame::Unrecoverable(
            malformed.unwrap_or_else(|| "a message needs a Content-Length header".to_string()),
        );
    };
    if length > MAX_MESSAGE_BYTES as u64 {
        return Frame::Unrecoverable(format!(
            "the LSP message exceeds the {MAX_MESSAGE_BYTES}-byte transport limit"
        ));
    }
    if let Some(why) = malformed {
        return match discard_exact(input, length) {
            Ok(true) => Frame::Malformed(why),
            Ok(false) => {
                Frame::Malformed("the message is shorter than its Content-Length".to_string())
            }
            Err(error) => Frame::Io(error),
        };
    }
    if length > message_limit as u64 {
        return match discard_exact(input, length) {
            Ok(true) => Frame::Malformed(format!(
                "the LSP message exceeds the {message_limit}-byte limit"
            )),
            Ok(false) => {
                Frame::Malformed("the message is shorter than its Content-Length".to_string())
            }
            Err(error) => Frame::Io(error),
        };
    }
    let length = length as usize;
    let mut body = Vec::new();
    if body.try_reserve_exact(length).is_err() {
        return match discard_exact(input, length as u64) {
            Ok(true) => Frame::Malformed("the LSP message cannot be allocated".to_string()),
            Ok(false) => {
                Frame::Malformed("the message is shorter than its Content-Length".to_string())
            }
            Err(error) => Frame::Io(error),
        };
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
        Ok(value) => Frame::Message(value),
        Err(_) => Frame::Malformed("the message body is not JSON".to_string()),
    }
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

fn prepare_initialize(
    request: &CompilerRequest,
    service: &mut Service,
    root: Option<&str>,
    id: Option<&Value>,
    result: &Value,
) -> Result<(Option<String>, Option<String>), QueryError> {
    let warning = if let Some(root) = root {
        match service.call_prepared_with_request(request, "open", &json!({ "root": root }), &[], |_| {
            prepare_reply(request, id, result)
        }) {
            Ok(body) => return Ok((body, None)),
            Err(error @ QueryError::Compiler(CompilerError::Load(_)))
            | Err(error @ QueryError::Request(_)) => {
                Some(request.prepare_json(&json!({
                    "jsonrpc": "2.0",
                    "method": "window/showMessage",
                    "params": { "type": 1, "message": format!("Wizzy: workspace was not loaded: {error}") },
                }))?)
            }
            Err(error) => return Err(error),
        }
    } else {
        None
    };
    let response = prepare_reply(request, id, result)?;
    request.try_publish()?;
    Ok((response, warning))
}

fn prepare_reply(
    request: &CompilerRequest,
    id: Option<&Value>,
    result: &Value,
) -> Result<Option<String>, QueryError> {
    id.map(|id| {
        request
            .prepare_json(&json!({ "jsonrpc": "2.0", "id": id, "result": result }))
            .map_err(QueryError::from)
    })
    .transpose()
}

fn publish_reply(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    result: Value,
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

fn write_prepared_message(out: &mut dyn Write, body: &str) -> std::io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

fn write_message(out: &mut dyn Write, payload: &Value) -> std::io::Result<()> {
    let body = payload.to_string();
    write_prepared_message(out, &body)
}

fn reply(out: &mut dyn Write, id: Option<Value>, result: Value) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_message(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn error(out: &mut dyn Write, id: Value, code: i32, message: &str) -> std::io::Result<()> {
    write_message(
        out,
        &json!({
            "jsonrpc": "2.0",
            "id": id,
            "error": { "code": code, "message": message },
        }),
    )
}

fn invalid_params(out: &mut dyn Write, id: Option<Value>, message: &str) -> std::io::Result<()> {
    match id {
        Some(id) => error(out, id, -32602, message),
        None => Ok(()),
    }
}

fn request_failed<E: serde::Serialize + std::fmt::Display + ?Sized>(
    out: &mut dyn Write,
    id: Option<Value>,
    failure: &E,
) -> std::io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    let data = serde_json::to_value(failure).map_err(std::io::Error::other)?;
    let mut error = json!({"code": failure_code(&data, -32803), "message": failure.to_string()});
    if data.is_object() {
        error["data"] = data;
    }
    write_message(out, &json!({"jsonrpc": "2.0", "id": id, "error": error}))
}

/// A request the client cancelled answers with the code LSP reserves for it,
/// whatever the caller would have said otherwise.
fn failure_code(data: &Value, code: i32) -> i32 {
    if data.get("code").and_then(Value::as_str) == Some(CompilerError::Cancelled.code()) {
        -32800
    } else {
        code
    }
}

fn publish_failure<E: serde::Serialize + std::fmt::Display + ?Sized>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    code: i32,
    failure: &E,
) -> std::io::Result<()> {
    let Some(id) = id else { return Ok(()) };
    let prepared = (|| -> Result<String, QueryError> {
        request.poll()?;
        let data = serde_json::to_value(failure)
            .map_err(|error| format!("cannot encode request failure: {error}"))?;
        let mut error =
            json!({ "code": failure_code(&data, code), "message": failure.to_string() });
        if data.is_object() {
            error["data"] = data;
        }
        let body = request.prepare_json(&json!({ "jsonrpc": "2.0", "id": id, "error": error }))?;
        request.try_publish()?;
        Ok(body)
    })();
    match prepared {
        Ok(body) => write_prepared_message(out, &body),
        Err(error) => request_failed(out, Some(id), &error),
    }
}

fn publish_request_failed<E: serde::Serialize + std::fmt::Display + ?Sized>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: &E,
) -> std::io::Result<()> {
    publish_failure(out, request, id, -32803, failure)
}

fn publish_invalid_params(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    message: &str,
) -> std::io::Result<()> {
    publish_failure(out, request, id, -32602, message)
}

fn publish_query_failed(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: &QueryError,
) -> std::io::Result<()> {
    match failure {
        QueryError::Request(message) => publish_invalid_params(out, request, id, message),
        QueryError::Compiler(_) => publish_request_failed(out, request, id, failure),
    }
}

fn show_error(out: &mut dyn Write, message: &str) -> std::io::Result<()> {
    notify(
        out,
        "window/showMessage",
        json!({ "type": 1, "message": format!("Wizzy: {message}") }),
    )
}

fn notify(out: &mut dyn Write, method: &str, params: Value) -> std::io::Result<()> {
    write_message(
        out,
        &json!({ "jsonrpc": "2.0", "method": method, "params": params }),
    )
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::{Value, json};

    use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

    use crate::queries::QueryError;
    use crate::serve::tests::{PROGRAM, scratch};

    use super::{
        Cancellations, ClientCapabilities, LspPosition, completion_items, definition_location,
        diagnostic_publications, hover_text, query_column, request_failed, to_uri, workspace_edit,
    };

    #[test]
    fn a_diagnostic_batch_shares_one_answer_limit_and_rolls_back_as_a_whole() {
        use super::{DocumentChange, prepare_documents, prepare_publications, version_key};
        use crate::queries::{QueryError, Service};
        use wizc::compiler_control::{
            CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
        };

        let file = "untitled:publication-a";
        let other = "untitled:publication-b";
        let original = "fn value() -> Int { 1 }\n";
        let changed = "fn value() -> Int { missing }\n";
        let mut service = Service::new();
        service.open_buffer(file, original.to_string()).unwrap();
        service
            .open_buffer(other, "fn other() {}\n".to_string())
            .unwrap();
        let mut uris: std::collections::HashMap<String, String> = [
            (version_key(file), file.to_string()),
            (version_key(other), other.to_string()),
        ]
        .into();
        let mut versions: std::collections::HashMap<String, i64> =
            [(version_key(file), 1), (version_key(other), 1)].into();
        let mut published = uris.clone();
        let mut next_versions = versions.clone();
        next_versions.insert(version_key(file), 2);
        let revision = service.session_of(file).unwrap().revision(file);

        let mut expected = Service::new();
        expected.open_buffer(file, changed.to_string()).unwrap();
        expected
            .open_buffer(other, "fn other() {}\n".to_string())
            .unwrap();
        let prepared = prepare_publications(
            &CompilerRequest::new(CompilerProfile::default()),
            expected.view(),
            uris.clone(),
            next_versions.clone(),
            &published,
        )
        .unwrap();
        assert_eq!(prepared.bodies.len(), 2);
        let exact = prepared
            .bodies
            .iter()
            .map(|body| body.len() as u64)
            .sum::<u64>();
        assert!(exact > prepared.bodies[0].len() as u64);
        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: exact - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let rejected = prepare_documents(
            &request,
            &mut service,
            DocumentChange::Open {
                file,
                source: changed,
            },
            uris.clone(),
            next_versions.clone(),
            &published,
        );
        assert!(matches!(
            rejected,
            Err(QueryError::Compiler(CompilerError::BudgetExceeded { .. }))
        ));
        assert_eq!(
            service.session_of(file).unwrap().source(file),
            Some(original)
        );
        assert_eq!(service.session_of(file).unwrap().revision(file), revision);
        assert_eq!(versions[&version_key(file)], 1);
        assert_eq!(published, uris);
        assert!(matches!(
            request.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));

        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: exact,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let prepared = prepare_documents(
            &request,
            &mut service,
            DocumentChange::Open {
                file,
                source: changed,
            },
            uris.clone(),
            next_versions,
            &published,
        )
        .unwrap();
        assert_eq!(
            prepared
                .bodies
                .iter()
                .map(|body| body.len() as u64)
                .sum::<u64>(),
            exact
        );
        let mut output = Vec::new();
        prepared
            .commit(&mut output, &mut uris, &mut versions, &mut published)
            .unwrap();
        assert_eq!(
            service.session_of(file).unwrap().source(file),
            Some(changed)
        );
        assert_eq!(versions[&version_key(file)], 2);
        let messages = unframe(&output);
        assert_eq!(messages.len(), 2);
        assert_eq!(messages[0]["method"], "textDocument/publishDiagnostics");
        assert_eq!(messages[0]["params"]["uri"], file);
        assert_eq!(messages[0]["params"]["version"], 2);
        assert_eq!(messages[1]["method"], "textDocument/publishDiagnostics");
        assert_eq!(messages[1]["params"]["uri"], other);
        assert_eq!(messages[1]["params"]["version"], 1);
        assert!(
            !messages[0]["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(
            messages[1]["params"]["diagnostics"]
                .as_array()
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn cancelling_a_ready_open_or_close_keeps_documents_and_publications() {
        use super::{DocumentChange, prepare_documents, prepare_publications, version_key};
        use crate::queries::{QueryError, Service};
        use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

        for close in [false, true] {
            let file = "untitled:late-publication";
            let original = "fn value() -> Int { 1 }\n";
            let changed = "fn value() -> Int { missing }\n";
            let mut service = Service::new();
            service.open_buffer(file, original.to_string()).unwrap();
            let mut uris: std::collections::HashMap<String, String> =
                [(version_key(file), file.to_string())].into();
            let mut versions: std::collections::HashMap<String, i64> =
                [(version_key(file), 1)].into();
            let mut published = uris.clone();
            let revision = service.session_of(file).unwrap().revision(file);
            let mut next_uris = uris.clone();
            let mut next_versions = versions.clone();
            if close {
                next_uris.remove(&version_key(file));
                next_versions.remove(&version_key(file));
            } else {
                next_versions.insert(version_key(file), 2);
            }
            let request = CompilerRequest::new(CompilerProfile::default());
            let cancel = request.cancel_handle();
            let prepare = |view: crate::queries::WorkspaceView<'_>| {
                let prepared = prepare_publications(
                    &request,
                    view,
                    next_uris.clone(),
                    next_versions.clone(),
                    &published,
                )?;
                assert_eq!(prepared.bodies.len(), 1);
                let notification: Value = serde_json::from_str(&prepared.bodies[0]).unwrap();
                if close {
                    assert_eq!(
                        notification,
                        json!({
                            "jsonrpc": "2.0",
                            "method": "textDocument/publishDiagnostics",
                            "params": { "uri": file, "diagnostics": [] },
                        })
                    );
                } else {
                    assert_eq!(notification["method"], "textDocument/publishDiagnostics");
                    assert_eq!(notification["params"]["uri"], file);
                    assert_eq!(notification["params"]["version"], 2);
                    assert!(
                        !notification["params"]["diagnostics"]
                            .as_array()
                            .unwrap()
                            .is_empty()
                    );
                }
                assert!(cancel.cancel());
                Ok(prepared)
            };
            let rejected = if close {
                service.close_view_prepared_with_request(&request, file, prepare)
            } else {
                service.open_buffer_view_prepared_with_request(
                    &request,
                    file,
                    changed.to_string(),
                    prepare,
                )
            };
            assert!(matches!(
                rejected,
                Err(QueryError::Compiler(CompilerError::Cancelled))
            ));
            assert_eq!(
                service.session_of(file).unwrap().source(file),
                Some(original)
            );
            assert_eq!(service.session_of(file).unwrap().revision(file), revision);
            assert_eq!(versions[&version_key(file)], 1);
            assert_eq!(published, uris);

            let request = CompilerRequest::new(CompilerProfile::default());
            let change = if close {
                DocumentChange::Close { file }
            } else {
                DocumentChange::Open {
                    file,
                    source: changed,
                }
            };
            let prepared = prepare_documents(
                &request,
                &mut service,
                change,
                next_uris,
                next_versions,
                &published,
            )
            .unwrap();
            let mut output = Vec::new();
            prepared
                .commit(&mut output, &mut uris, &mut versions, &mut published)
                .unwrap();
            if close {
                assert!(service.session_of(file).is_none());
                assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
                assert!(
                    unframe(&output)[0]["params"]["diagnostics"]
                        .as_array()
                        .unwrap()
                        .is_empty()
                );
            } else {
                assert_eq!(
                    service.session_of(file).unwrap().source(file),
                    Some(changed)
                );
                assert_eq!(versions[&version_key(file)], 2);
            }
        }
    }

    /// Frames a script the way an editor does, runs the server, and unframes
    /// what came back.
    fn talk(messages: &[Value]) -> Vec<Value> {
        talk_raw(&frame(messages)).0
    }

    fn frame(messages: &[Value]) -> Vec<u8> {
        let mut input = Vec::new();
        for message in messages {
            let body = message.to_string();
            input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
            input.extend_from_slice(body.as_bytes());
        }
        input
    }

    fn talk_raw(input: &[u8]) -> (Vec<Value>, bool) {
        let mut out = Vec::new();
        let ok = super::run(Cursor::new(input.to_vec()), &mut out).is_ok();
        (unframe(&out), ok)
    }

    fn unframe(bytes: &[u8]) -> Vec<Value> {
        let mut out = Vec::new();
        let mut rest = bytes;
        while let Some(at) = find(rest, b"\r\n\r\n") {
            let header = std::str::from_utf8(&rest[..at]).expect("utf-8 header");
            let length: usize = header
                .lines()
                .find_map(|line| line.strip_prefix("Content-Length:"))
                .and_then(|value| value.trim().parse().ok())
                .expect("a length");
            let start = at + 4;
            let body = &rest[start..start + length];
            out.push(serde_json::from_slice(body).expect("a message"));
            rest = &rest[start + length..];
        }
        out
    }

    fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
        haystack
            .windows(needle.len())
            .position(|window| window == needle)
    }

    fn code_action_initialize_params() -> Value {
        json!({
            "capabilities": {
                "textDocument": {
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": { "valueSet": ["", "quickfix"] },
                        },
                    },
                },
            },
        })
    }

    fn opened(path: &str, text: &str) -> Vec<Value> {
        vec![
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
                        "uri": to_uri(path),
                        "languageId": "wizzy",
                        "version": 1,
                        "text": text,
                    },
                },
            }),
        ]
    }

    fn bye() -> Vec<Value> {
        vec![
            json!({ "jsonrpc": "2.0", "id": 99, "method": "shutdown", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]
    }

    fn script(parts: &[&[Value]]) -> Vec<Value> {
        let mut all = Vec::new();
        for part in parts {
            all.extend(part.iter().cloned());
        }
        all
    }

    fn publishes<'a>(out: &'a [Value], path: &str) -> Option<&'a Value> {
        out.iter().rfind(|m| {
            m["method"] == json!("textDocument/publishDiagnostics")
                && m["params"]["uri"]
                    .as_str()
                    .is_some_and(|u| u.contains(path))
        })
    }

    fn reply(out: &[Value], id: i64) -> Value {
        out.iter()
            .find(|m| m["id"] == json!(id))
            .unwrap_or_else(|| panic!("a reply to {id}"))
            .clone()
    }

    const BROKEN: &str = "fn main() {\n    print(\"hi\")\n}\n";

    #[test]
    fn a_cancellation_notification_is_accepted_without_a_reply() {
        let out = talk(&script(&[
            &[
                json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": 1234 } }),
                json!({ "jsonrpc": "2.0", "id": 2, "method": "$/cancelRequest", "params": { "id": 1234 } }),
            ],
            &bye(),
        ]));
        assert!(reply(&out, 1)["result"].is_object());
        assert_eq!(reply(&out, 2)["error"]["code"], -32600);
        assert!(reply(&out, 99)["result"].is_null());
        assert!(out.iter().all(|message| message["id"] != json!(1234)));
    }

    #[test]
    fn a_cancellation_reaches_a_queued_request_or_the_one_in_flight() {
        let cancellations = Cancellations::default();
        let request =
            |id: i32| json!({ "jsonrpc": "2.0", "id": id, "method": "shutdown", "params": {} });
        let cancel = |id: i32| json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": id } });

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
        cancellations.observe(&cancel_with(json!("8")));
        assert_eq!(later.poll(), Ok(()));
        cancellations.observe(&cancel(8));
        assert_eq!(later.poll(), Err(CompilerError::Cancelled));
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
                    cancellations.observe(&cancel_with(json!(round)));
                })
            };
            drop(in_flight);

            let next = CompilerRequest::new(CompilerProfile::default());
            let _in_flight = cancellations.begin(&json!(round + 1), next.cancel_handle());
            racing.join().expect("the reader thread");

            assert_eq!(next.poll(), Ok(()));
        }
    }

    /// The three orderings the racing test above explores, each held still: a
    /// cancel that arrives while a request is in flight reaches that request's
    /// operation; one that arrives after the request retired reaches nothing;
    /// and a stale handle to a retired operation cannot reach the operation the
    /// next request runs under, even when the client reuses the id.
    #[test]
    fn a_cancellation_after_retirement_reaches_nothing_and_a_stale_handle_reaches_nothing_new() {
        let cancellations = Cancellations::default();

        let first = CompilerRequest::new(CompilerProfile::default());
        let stale = first.cancel_handle();
        let in_flight = cancellations.begin(&json!(1), first.cancel_handle());
        cancellations.observe(&cancel_with(json!(1)));
        assert_eq!(first.poll(), Err(CompilerError::Cancelled));
        drop(in_flight);

        let second = CompilerRequest::new(CompilerProfile::default());
        cancellations.observe(&cancel_with(json!(2)));
        let in_flight = cancellations.begin(&json!(2), second.cancel_handle());
        assert_eq!(
            second.poll(),
            Ok(()),
            "a cancel before the request began reaches nothing"
        );
        drop(in_flight);
        cancellations.observe(&cancel_with(json!(2)));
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
        cancellations.observe(&cancel_with(json!(1)));
        assert_eq!(third.poll(), Err(CompilerError::Cancelled));
    }

    fn cancel_with(id: Value) -> Value {
        json!({ "jsonrpc": "2.0", "method": "$/cancelRequest", "params": { "id": id } })
    }

    #[test]
    fn a_cancelled_answer_carries_the_request_cancelled_code() {
        let mut out = Vec::new();
        request_failed(
            &mut out,
            Some(json!(4)),
            &QueryError::Compiler(CompilerError::Cancelled),
        )
        .unwrap();
        request_failed(
            &mut out,
            Some(json!(5)),
            &QueryError::Request("no such position".into()),
        )
        .unwrap();
        let out = unframe(&out);
        assert_eq!(reply(&out, 4)["error"]["code"], -32800);
        assert_eq!(
            reply(&out, 4)["error"]["data"]["code"],
            json!("compiler-cancelled")
        );
        assert_eq!(reply(&out, 5)["error"]["code"], -32803);
    }

    #[test]
    fn initialize_announces_what_the_server_can_do() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &bye(),
        ]));
        let capabilities = &out[0]["result"]["capabilities"];
        assert_eq!(capabilities["hoverProvider"], json!(true));
        assert_eq!(capabilities["definitionProvider"], json!(true));
        assert_eq!(capabilities["renameProvider"], json!(true));
        assert_eq!(capabilities["documentFormattingProvider"], json!(true));
        assert_eq!(capabilities["codeActionProvider"], json!(false));
        // Positions cross the wire in UTF-16, and the server says so.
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
        let out = talk(&script(&[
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
        assert_eq!(reply(&out, 1)["error"]["code"], -32002);
        assert!(reply(&out, 2)["result"].is_object());
        assert_eq!(reply(&out, 3)["error"]["code"], -32600);
    }

    #[test]
    fn initialize_refuses_a_position_encoding_the_server_cannot_honor() {
        let out = talk(&[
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
        assert_eq!(reply(&out, 1)["error"]["code"], -32602);
        assert!(reply(&out, 2)["result"].is_object());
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
        let out = talk(&script(&[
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
            publishes(&out, "main.wzi").expect("workspace diagnostics")["params"]["diagnostics"]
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
    fn semantic_rename_uses_client_versions_for_open_documents() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-rename-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project directory");
        let models = root.join("src/models.wzi");
        let main = root.join("src/main.wzi");
        let models_source =
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi");
        std::fs::write(&models, models_source).expect("models source");
        std::fs::write(
            &main,
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
        )
        .expect("main source");
        let document = json!({ "uri": to_uri(&models.display().to_string()) });
        let out = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "rootPath": root.display().to_string(),
                    "capabilities": {
                        "workspace": { "workspaceEdit": { "documentChanges": true } },
                    },
                },
            })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": to_uri(&models.display().to_string()),
                        "languageId": "wizzy",
                        "version": 7,
                        "text": models_source,
                    },
                },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": document,
                    "position": { "line": 18, "character": 8 },
                    "newName": "describe_user",
                },
            })],
            &bye(),
        ]));
        let changes = reply(&out, 2)["result"]["documentChanges"]
            .as_array()
            .expect("document changes")
            .clone();
        let diagnostics = out
            .iter()
            .rfind(|message| {
                message["method"] == "textDocument/publishDiagnostics"
                    && message["params"]["uri"] == document["uri"]
            })
            .expect("versioned diagnostics");
        assert_eq!(diagnostics["params"]["version"], 7);
        assert_eq!(changes.len(), 2, "{changes:?}");
        assert!(
            changes.iter().any(|change| {
                change["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("models.wzi"))
                    && change["textDocument"]["version"] == 7
            }),
            "{changes:?}"
        );
        assert!(
            changes.iter().any(|change| {
                change["textDocument"]["uri"]
                    .as_str()
                    .is_some_and(|uri| uri.ends_with("main.wzi"))
                    && change["textDocument"]["version"].is_null()
            }),
            "{changes:?}"
        );
        assert!(changes.iter().any(|change| {
            change["edits"]
                .as_array()
                .is_some_and(|edits| edits.iter().any(|edit| edit["newText"] == "describe_user"))
        }));
        std::fs::remove_dir_all(root).expect("remove scratch project");
    }

    #[test]
    fn workspace_edit_schema_errors_abort_the_whole_refactor() {
        let path = "untitled:atomic-rename.wzi";
        let mut service = crate::queries::Service::new();
        service
            .open_buffer(path, PROGRAM.to_string())
            .expect("open buffer");
        let versions = std::collections::HashMap::new();
        let uris = std::collections::HashMap::new();
        let valid_group = || {
            json!({
                "file": path,
                "revision": 0,
                "edits": [{
                    "span": { "start": 0, "end": 2 },
                    "replacement": "fn",
                }],
            })
        };
        let cases = [
            (
                json!({
                    "edits": [
                        valid_group(),
                        {
                            "file": "untitled:unknown.wzi",
                            "revision": 0,
                            "edits": [],
                        },
                    ],
                    "renames": [],
                }),
                "unknown file",
            ),
            (
                json!({
                    "edits": [{
                        "file": path,
                        "revision": 0,
                        "edits": [{
                            "span": { "start": 0, "end": u64::from(u32::MAX) + 1 },
                            "replacement": "fn",
                        }],
                    }],
                    "renames": [],
                }),
                "invalid span end",
            ),
            (
                json!({
                    "edits": [{
                        "file": path,
                        "revision": 0,
                        "edits": [{
                            "span": { "start": 2, "end": 1 },
                            "replacement": "fn",
                        }],
                    }],
                    "renames": [],
                }),
                "reversed byte span",
            ),
            (
                json!({
                    "edits": [{
                        "file": path,
                        "revision": 0,
                        "edits": [{
                            "span": { "start": 0, "end": 2 },
                            "replacement": null,
                        }],
                    }],
                    "renames": [],
                }),
                "no replacement",
            ),
            (
                json!({
                    "edits": [{
                        "file": path,
                        "revision": 1,
                        "edits": [],
                    }],
                    "renames": [],
                }),
                "stale revision",
            ),
            (
                json!({
                    "edits": [{
                        "file": path,
                        "revision": 0,
                        "edits": [
                            {
                                "span": { "start": 0, "end": 2 },
                                "replacement": "fn",
                            },
                            {
                                "span": { "start": 1, "end": 3 },
                                "replacement": "xx",
                            },
                        ],
                    }],
                    "renames": [],
                }),
                "overlap",
            ),
            (
                json!({
                    "edits": [valid_group(), valid_group()],
                    "renames": [],
                }),
                "more than one edit group",
            ),
        ];
        for (change, expected) in cases {
            let error = workspace_edit(
                &service,
                &versions,
                &uris,
                ClientCapabilities::default(),
                &change,
            )
            .expect_err("schema drift must abort the rename");
            assert!(error.contains(expected), "{error:?}");
        }

        let malformed_rename = json!({
            "edits": [valid_group()],
            "renames": [{
                "old_file": path,
                "new_file": null,
                "revision": 0,
            }],
        });
        let error = workspace_edit(
            &service,
            &versions,
            &uris,
            ClientCapabilities {
                document_changes: true,
                rename_files: true,
                ..ClientCapabilities::default()
            },
            &malformed_rename,
        )
        .expect_err("a malformed file operation must abort the rename");
        assert!(error.contains("no new file"), "{error:?}");
    }

    #[test]
    fn baseline_clients_receive_the_changes_form_of_workspace_edit() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-baseline-rename-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project directory");
        let path = root.join("src/main.wzi");
        std::fs::write(&path, PROGRAM).expect("project entry");
        let uri = to_uri(&path.to_string_lossy());
        let out = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": { "rootPath": root.to_string_lossy() },
            })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": uri },
                    "position": { "line": 5, "character": 18 },
                    "newName": "triple",
                },
            })],
            &bye(),
        ]));
        let answer = reply(&out, 2);
        let edit = &answer["result"];
        assert!(edit["documentChanges"].is_null(), "{edit}");
        let changes = edit["changes"]
            .as_object()
            .unwrap_or_else(|| panic!("baseline changes: {answer}"));
        assert!(changes.contains_key(&uri), "{changes:?}");
        assert!(
            changes[&uri]
                .as_array()
                .is_some_and(|edits| edits.iter().any(|edit| edit["newText"] == "triple"))
        );
        std::fs::remove_dir_all(root).expect("remove scratch project");
    }

    #[test]
    fn module_rename_includes_lsp_rename_file() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-module-rename-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("src")).expect("project directory");
        let models = root.join("src/models.wzi");
        std::fs::write(
            &models,
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/models.wzi"),
        )
        .expect("models source");
        std::fs::write(
            root.join("src/main.wzi"),
            include_str!("../../wizc/tests/fixtures/embedded/projects/rename/semantic/main.wzi"),
        )
        .expect("main source");
        let out = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "rootPath": root.display().to_string(),
                    "capabilities": {
                        "workspace": {
                            "workspaceEdit": {
                                "documentChanges": true,
                                "resourceOperations": ["rename"],
                            },
                        },
                    },
                },
            })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": to_uri(&models.display().to_string()) },
                    "position": { "line": 0, "character": 0 },
                    "newName": "entities",
                },
            })],
            &bye(),
        ]));
        let changes = reply(&out, 2)["result"]["documentChanges"]
            .as_array()
            .expect("document changes")
            .clone();
        let rename = changes
            .iter()
            .find(|change| change["kind"] == "rename")
            .expect("RenameFile");
        assert!(rename["oldUri"].as_str().unwrap().ends_with("models.wzi"));
        assert!(rename["newUri"].as_str().unwrap().ends_with("entities.wzi"));

        let unsupported = talk(&script(&[
            &[json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "rootPath": root.display().to_string(),
                    "capabilities": {
                        "workspace": { "workspaceEdit": { "documentChanges": true } },
                    },
                },
            })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/rename",
                "params": {
                    "textDocument": { "uri": to_uri(&models.display().to_string()) },
                    "position": { "line": 0, "character": 0 },
                    "newName": "entities",
                },
            })],
            &bye(),
        ]));
        assert_eq!(reply(&unsupported, 2)["error"]["code"], -32803);
        std::fs::remove_dir_all(root).expect("remove scratch project");
    }

    #[test]
    fn opening_a_document_publishes_its_diagnostics() {
        let path = scratch("lsp_open.wzi", PROGRAM);
        let out = talk(&script(&[&opened(&path, BROKEN), &bye()]));
        let found = publishes(&out, "lsp_open.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
        assert_eq!(found[0]["severity"], json!(1));
    }

    #[test]
    fn a_clean_file_publishes_an_empty_list_so_squiggles_clear() {
        let path = scratch("lsp_clean.wzi", PROGRAM);
        let out = talk(&script(&[&opened(&path, PROGRAM), &bye()]));
        assert_eq!(
            publishes(&out, "lsp_clean.wzi").expect("a publish")["params"]["diagnostics"],
            json!([])
        );
    }

    #[test]
    fn a_save_snapshot_replaces_the_open_buffer_before_publication() {
        let path = scratch("lsp_save_snapshot.wzi", PROGRAM);
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didSave",
                "params": {
                    "textDocument": { "uri": to_uri(&path) },
                    "text": BROKEN,
                },
            })],
            &bye(),
        ]));
        let diagnostics = publishes(&out, "lsp_save_snapshot.wzi")
            .expect("save publication")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0]["code"], "missing-effect");
    }

    #[test]
    fn a_second_document_does_not_evict_the_first() {
        let first = scratch("lsp_first.wzi", BROKEN);
        let second = scratch("lsp_second.wzi", PROGRAM);
        let document = json!({ "uri": to_uri(&first) });
        let out = talk(&script(&[
            &opened(&first, BROKEN),
            &opened(&second, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didSave",
                    "params": { "textDocument": document },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        // The first file's diagnostics are still refreshed...
        let found = publishes(&out, "lsp_first.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        // ...and formatting it still works.
        assert!(reply(&out, 2)["result"].is_array(), "{:?}", reply(&out, 2));
    }

    #[test]
    fn a_shared_module_diagnostic_is_published_once() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-shared-diagnostic-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch directory");
        let numbers = root.join("numbers.wzi");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        let entry = "import numbers as numbers\n\nfn main() {\n    let _ = numbers.value()\n}\n";
        std::fs::write(&numbers, "pub fn value() -> Int { \"wrong\" }\n")
            .expect("broken shared module");
        std::fs::write(&first, entry).expect("first entry");
        std::fs::write(&second, entry).expect("second entry");
        let numbers_uri = to_uri(&numbers.to_string_lossy());
        let out = talk(&script(&[
            &opened(&first.to_string_lossy(), entry),
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": to_uri(&second.to_string_lossy()),
                        "languageId": "wizzy",
                        "version": 1,
                        "text": entry,
                    },
                },
            })],
            &bye(),
        ]));
        let diagnostics = out
            .iter()
            .rfind(|message| {
                message["method"] == "textDocument/publishDiagnostics"
                    && message["params"]["uri"] == numbers_uri
            })
            .expect("shared diagnostics")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostic list");
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn a_buffer_with_no_file_on_disk_is_still_a_program() {
        let out = talk(&script(&[&opened("untitled1.wzi", BROKEN), &bye()]));
        let found = publishes(&out, "untitled1.wzi").expect("a publish")["params"]["diagnostics"]
            .as_array()
            .expect("diagnostics")
            .clone();
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
    }

    #[test]
    fn a_change_with_nothing_in_it_changes_nothing() {
        let path = scratch("lsp_nochange.wzi", PROGRAM);
        let document = json!({ "uri": to_uri(&path), "version": 2 });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didChange",
                    "params": { "textDocument": document, "contentChanges": [] },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
        assert_eq!(edits[0]["newText"], json!(PROGRAM), "the document survived");
    }

    #[test]
    fn a_range_change_is_ignored_rather_than_obeyed() {
        // The server advertises whole-document sync; a client sending ranges
        // must not have its buffer replaced by the fragment.
        let path = scratch("lsp_range.wzi", PROGRAM);
        let document = json!({ "uri": to_uri(&path), "version": 2 });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "method": "textDocument/didChange",
                    "params": {
                        "textDocument": document,
                        "contentChanges": [{
                            "range": {
                                "start": { "line": 0, "character": 0 },
                                "end": { "line": 0, "character": 1 },
                            },
                            "text": "x",
                        }],
                    },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/formatting",
                    "params": { "textDocument": document, "options": {} },
                }),
            ],
            &bye(),
        ]));
        let edits = reply(&out, 2)["result"].as_array().expect("edits").clone();
        assert_eq!(edits[0]["newText"], json!(PROGRAM));
    }

    #[test]
    fn positions_and_ranges_are_utf16() {
        // `tag` sits at UTF-16 character 26 and byte column 32: three astral
        // emoji ahead of it count two units each and four bytes each.
        let source = "fn main() uses io {\n    let tag = 1\n    let xs = [\"🎉🎉🎉\", \"{tag}\"]\n    print(\"{xs}\")\n}\n";
        let path = scratch("lsp_wide.wzi", source);
        let document = json!({ "uri": to_uri(&path) });
        let out = talk(&script(&[
            &opened(&path, source),
            &[json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/definition",
                "params": { "textDocument": document, "position": { "line": 2, "character": 26 } },
            })],
            &bye(),
        ]));
        let found = reply(&out, 2);
        assert_eq!(
            found["result"]["range"]["start"]["line"],
            json!(1),
            "{found}"
        );
    }

    #[test]
    fn a_position_between_utf16_surrogates_is_not_reinterpreted() {
        let path = "untitled:utf16-boundary.wzi";
        let source = "fn main() {\n    let xs = [\"🎉\"]\n}\n";
        let mut service = crate::queries::Service::new();
        service
            .open_buffer(path, source.to_string())
            .expect("open buffer");

        let position = LspPosition {
            path: path.to_string(),
            line: 1,
            character: 16,
        };
        assert!(query_column(&service, &position).is_err());

        let out = talk(&script(&[
            &opened(path, source),
            &[json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "textDocument/hover",
                "params": {
                    "textDocument": { "uri": path },
                    "position": { "line": 1, "character": 16 },
                },
            })],
            &bye(),
        ]));
        assert_eq!(reply(&out, 2)["error"]["code"], -32602);
    }

    #[test]
    fn malformed_query_results_never_become_plausible_editor_answers() {
        use crate::queries::QueryError;
        use wizc::api::FileDiagnostic;
        use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
        use wizc::diagnostics::Severity;

        let path = "untitled:query-schema.wzi";
        let mut service = crate::queries::Service::new();
        service
            .open_buffer(path, PROGRAM.to_string())
            .expect("open buffer");
        let uris = std::collections::HashMap::new();
        let versions = std::collections::HashMap::new();

        assert!(hover_text(&json!({})).is_err());
        assert!(
            definition_location(
                &service,
                &uris,
                &json!({
                    "file": path,
                    "span": { "start": 0, "end": u64::from(u32::MAX) + 1 },
                }),
            )
            .is_err()
        );
        assert!(
            completion_items(
                &[json!({ "name": "value", "kind": "future_kind", "ty": "Int" })],
                &[],
                ClientCapabilities::default(),
            )
            .is_err()
        );

        let diagnostic = |code, severity, end, message| FileDiagnostic {
            file: path.to_string(),
            start: wizc::api::At { line: 0, column: 0 },
            end: wizc::api::At { line: 0, column: 0 },
            diagnostic: wizc::diagnostics::Diagnostic {
                severity,
                ..wizc::diagnostics::Diagnostic::error(code, wizc::span::Span::new(0, end), message)
            },
        };
        let diagnostics = [
            diagnostic("first", Severity::Error, 2, "valid before the bad entry"),
            diagnostic("second", Severity::Warning, u32::MAX, "outside the source"),
        ];
        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(matches!(
            diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics),
            Err(QueryError::Compiler(CompilerError::Invalidated))
        ));
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn typed_diagnostic_publications_preserve_utf16_payloads_and_clean_files() {
        use crate::queries::{QueryError, Service};
        use wizc::api::{At, FileDiagnostic};
        use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
        use wizc::diagnostics::{Diagnostic, Severity};
        use wizc::span::Span;

        let file = "untitled:typed-diagnostics";
        let clean = "untitled:typed-clean";
        let mut service = Service::new();
        service
            .open_buffer(file, "// \u{e9}\u{1f600}\nfn main() {}\n".to_string())
            .unwrap();
        service
            .open_buffer(clean, "fn main() {}\n".to_string())
            .unwrap();
        let uris = std::collections::HashMap::from([(super::version_key(file), file.to_string())]);
        let versions = std::collections::HashMap::from([(super::version_key(file), 7)]);
        let diagnostics: Vec<_> = [("first", Severity::Error), ("second", Severity::Warning)]
            .into_iter()
            .map(|(code, severity)| FileDiagnostic {
                file: file.to_string(),
                start: At { line: 0, column: 3 },
                end: At { line: 0, column: 5 },
                diagnostic: Diagnostic {
                    severity,
                    ..Diagnostic::error(code, Span::new(3, 9), "Unicode")
                },
            })
            .collect();
        let request = CompilerRequest::new(CompilerProfile::default());
        let publications =
            diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics)
                .unwrap();
        let range = json!({
            "start": { "line": 0, "character": 3 },
            "end": { "line": 0, "character": 6 },
        });
        assert_eq!(
            publications,
            vec![
                (
                    super::version_key(file),
                    json!({ "uri": file, "version": 7, "diagnostics": [
                { "range": range, "severity": 1, "code": "first", "source": "wzi", "message": "Unicode" },
                { "range": range, "severity": 2, "code": "second", "source": "wzi", "message": "Unicode" },
            ] })
                ),
                (
                    super::version_key(clean),
                    json!({ "uri": clean, "diagnostics": [] })
                ),
            ]
        );
        request.try_publish().unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(request.cancel_handle().cancel());
        assert!(matches!(
            diagnostic_publications(&request, service.view(), &uris, &versions, &diagnostics),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn completion_fields_follow_the_clients_declared_capabilities() {
        let symbols = [
            json!({ "name": "answer", "kind": "constant", "ty": null }),
            json!({ "name": "Point", "kind": "struct", "ty": "Point" }),
        ];
        let baseline = completion_items(
            &symbols,
            &["answer".to_string()],
            ClientCapabilities::default(),
        )
        .expect("baseline completion items");
        assert_eq!(baseline[0]["kind"], 12);
        assert_eq!(baseline[1]["kind"], 7);
        assert!(baseline[0].get("detail").is_none());
        assert!(baseline[0].get("preselect").is_none());

        let extended = completion_items(
            &symbols,
            &["answer".to_string()],
            ClientCapabilities {
                completion_preselect: true,
                completion_kind_mask: u32::MAX,
                ..ClientCapabilities::default()
            },
        )
        .expect("extended completion items");
        assert_eq!(extended[0]["kind"], 21);
        assert_eq!(extended[1]["kind"], 22);
        assert_eq!(extended[0]["preselect"], true);

        let vendor_extended = ClientCapabilities::from_initialize(&json!({
            "capabilities": {
                "textDocument": {
                    "completion": {
                        "completionItemKind": { "valueSet": [0, 21, 118115] },
                    },
                },
            },
        }))
        .expect("completion kinds are an extensible LSP enumeration");
        let items = completion_items(&symbols, &[], vendor_extended).expect("completion items");
        assert_eq!(items[0]["kind"], 21);
        assert_eq!(items[1]["kind"], 7);

        assert!(
            ClientCapabilities::from_initialize(&code_action_initialize_params())
                .expect("code action literals are negotiated")
                .code_action_literals
        );

        for params in [
            json!({
                "capabilities": {
                    "textDocument": {
                        "completion": { "completionItem": { "preselectSupport": "yes" } },
                    },
                },
            }),
            json!({
                "capabilities": {
                    "textDocument": {
                        "completion": {
                            "completionItemKind": { "valueSet": [2147483648_u64] },
                        },
                    },
                },
            }),
            json!({
                "capabilities": {
                    "textDocument": { "codeAction": true },
                },
            }),
            json!({
                "capabilities": {
                    "textDocument": {
                        "codeAction": {
                            "codeActionLiteralSupport": {
                                "codeActionKind": {},
                            },
                        },
                    },
                },
            }),
            json!({
                "capabilities": {
                    "textDocument": {
                        "codeAction": {
                            "codeActionLiteralSupport": {
                                "codeActionKind": { "valueSet": [1] },
                            },
                        },
                    },
                },
            }),
        ] {
            assert!(ClientCapabilities::from_initialize(&params).is_err());
        }
    }

    #[test]
    fn a_fix_it_reaches_the_editor_as_a_code_action() {
        let path = scratch("lsp_fix.wzi", BROKEN);
        let document = json!({ "uri": to_uri(&path) });
        let out = talk(&script(&[
            &opened(&path, BROKEN),
            &[
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": document,
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 0 },
                        },
                        "context": { "diagnostics": [] },
                    },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 3, "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": document,
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 0 },
                        },
                        "context": { "diagnostics": [], "only": ["refactor"] },
                    },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 4, "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": document,
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 0, "character": 0 },
                        },
                        "context": { "diagnostics": "not an array" },
                    },
                }),
            ],
            &bye(),
        ]));
        let actions = reply(&out, 2)["result"]
            .as_array()
            .expect("actions")
            .clone();
        assert_eq!(actions.len(), 1, "{actions:?}");
        assert_eq!(actions[0]["kind"], json!("quickfix"));
        let edits = actions[0]["edit"]["changes"]
            .as_object()
            .expect("changes")
            .values()
            .next()
            .expect("edits")
            .as_array()
            .expect("a list")
            .clone();
        assert_eq!(edits[0]["newText"], json!(" uses io"));
        assert_eq!(reply(&out, 3)["result"], json!([]));
        assert_eq!(reply(&out, 4)["error"]["code"], -32602);
    }

    #[test]
    fn closing_a_document_clears_its_squiggles() {
        let path = scratch("lsp_close.wzi", BROKEN);
        let document = json!({ "uri": to_uri(&path) });
        let out = talk(&script(&[
            &opened(&path, BROKEN),
            &[json!({
                "jsonrpc": "2.0", "method": "textDocument/didClose",
                "params": { "textDocument": document },
            })],
            &bye(),
        ]));
        assert_eq!(
            publishes(&out, "lsp_close.wzi").expect("a publish")["params"]["diagnostics"],
            json!([])
        );
    }

    #[test]
    fn closing_an_import_buffer_republishes_the_restored_program() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-close-import-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch directory");
        let main = root.join("main.wzi");
        let imported = root.join("numbers.wzi");
        let main_source = "import numbers as numbers\n\nfn require_int(n: Int) -> Int { n }\n\nfn main() {\n    let _ = require_int(numbers.value())\n}\n";
        std::fs::write(&main, main_source).expect("main source");
        std::fs::write(&imported, "pub fn value() -> Int { 1 }\n").expect("saved import");
        let main_uri = to_uri(&main.to_string_lossy());
        let imported_uri = to_uri(&imported.to_string_lossy());

        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": main_uri,
                        "languageId": "wizzy",
                        "version": 1,
                        "text": main_source,
                    },
                },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didOpen",
                "params": {
                    "textDocument": {
                        "uri": imported_uri,
                        "languageId": "wizzy",
                        "version": 1,
                        "text": "pub fn value() -> String { \"wrong\" }\n",
                    },
                },
            })],
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didClose",
                "params": { "textDocument": { "uri": imported_uri } },
            })],
            &bye(),
        ]));
        let main_publications: Vec<&Value> = out
            .iter()
            .filter(|message| {
                message["method"] == "textDocument/publishDiagnostics"
                    && message["params"]["uri"] == main_uri
            })
            .collect();
        assert!(main_publications.len() >= 3, "{main_publications:?}");
        assert_eq!(
            main_publications.first().unwrap()["params"]["diagnostics"],
            json!([])
        );
        assert!(main_publications.iter().any(|publication| {
            publication["params"]["diagnostics"]
                .as_array()
                .is_some_and(|diagnostics| !diagnostics.is_empty())
        }));
        assert_eq!(
            main_publications.last().unwrap()["params"]["diagnostics"],
            json!([]),
            "closing the import must restore and republish its disk source"
        );
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn removing_an_import_clears_the_dropped_modules_diagnostics() {
        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-dropped-import-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).expect("scratch directory");
        let main = root.join("main.wzi");
        let imported = root.join("numbers.wzi");
        let source = "import numbers as numbers\n\nfn main() {}\n";
        std::fs::write(&main, source).expect("entry source");
        std::fs::write(&imported, "pub fn value() { print(\"x\") }\n").expect("import source");
        let imported_uri = to_uri(&imported.to_string_lossy());

        let out = talk(&script(&[
            &opened(&main.to_string_lossy(), source),
            &[json!({
                "jsonrpc": "2.0",
                "method": "textDocument/didChange",
                "params": {
                    "textDocument": {
                        "uri": to_uri(&main.to_string_lossy()),
                        "version": 2,
                    },
                    "contentChanges": [{ "text": "fn main() {}\n" }],
                },
            })],
            &bye(),
        ]));
        let publications: Vec<_> = out
            .iter()
            .filter(|message| {
                message["method"] == "textDocument/publishDiagnostics"
                    && message["params"]["uri"] == imported_uri
            })
            .collect();
        assert!(
            publications
                .first()
                .and_then(|message| message["params"]["diagnostics"].as_array())
                .is_some_and(|diagnostics| !diagnostics.is_empty()),
            "{publications:?}"
        );
        assert_eq!(
            publications.last().expect("the dropped module is cleared")["params"]["diagnostics"],
            json!([])
        );
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn a_bad_frame_is_an_error_not_a_disappearance() {
        let mut input = b"Content-Length: 3\r\n\r\nnot".to_vec();
        input.extend_from_slice(&frame(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 7, "method": "initialize", "params": {} })],
            &bye(),
        ])));
        let (out, ok) = talk_raw(&input);
        assert!(ok, "the server survived");
        assert_eq!(out[0]["error"]["code"], json!(-32700));
        // ...and the session kept going.
        assert!(out.iter().any(|m| m["id"] == json!(7)));
    }

    #[test]
    fn invalid_json_rpc_envelopes_are_rejected_before_dispatch() {
        let out = talk(&script(&[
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
        let errors: Vec<&Value> = out
            .iter()
            .filter(|message| message.get("error").is_some())
            .collect();
        assert_eq!(errors.len(), 7, "{errors:?}");
        assert_eq!(errors[0]["error"]["code"], -32600);
        assert_eq!(reply(&out, 1)["error"]["code"], -32600);
        assert_eq!(reply(&out, 2)["error"]["code"], -32600);
        assert_eq!(reply(&out, 3)["error"]["code"], -32602);
        assert!(reply(&out, 4)["result"].is_object());
    }

    #[test]
    fn custom_positional_params_are_routable_and_notifications_stay_silent() {
        let out = talk(&script(&[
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

        assert_eq!(reply(&out, 2)["error"]["code"], -32601);
        assert_eq!(reply(&out, 3)["error"]["code"], -32602);
        assert_eq!(reply(&out, 4)["error"]["code"], -32602);
        assert_eq!(
            out.iter()
                .filter(|message| message["method"] == "window/showMessage")
                .count(),
            1
        );
        assert!(!out.iter().any(|message| {
            message.get("error").is_some() && message.get("id").is_some_and(Value::is_null)
        }));
    }

    #[test]
    fn request_ids_obey_the_lsp_integer_range() {
        let out = talk(&script(&[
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

        assert!(reply(&out, i64::from(i32::MIN))["result"].is_object());
        assert_eq!(reply(&out, i64::from(i32::MAX))["error"]["code"], -32601);
        assert_eq!(
            out.iter()
                .filter(|message| { message["id"].is_null() && message["error"]["code"] == -32600 })
                .count(),
            2
        );
        assert!(
            out.iter().any(|message| {
                message["id"] == "string-id" && message["error"]["code"] == -32601
            })
        );
    }

    #[test]
    fn editor_lifecycle_rejections_preserve_the_latest_buffer() {
        let uri = "untitled:Lifecycle";
        let document = |version| json!({ "uri": uri, "version": version });
        let out = talk(&script(&[
            &[
                json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/formatting",
                    "params": { "textDocument": { "uri": uri } },
                }),
                json!({ "jsonrpc": "2.0", "id": 20, "method": "initialized", "params": {} }),
                json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didOpen",
                    "params": {
                        "textDocument": {
                            "uri": uri,
                            "languageId": "wizzy",
                            "version": 4,
                            "text": PROGRAM,
                        },
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didOpen",
                    "params": {
                        "textDocument": {
                            "uri": uri,
                            "languageId": "wizzy",
                            "version": 5,
                            "text": BROKEN,
                        },
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didChange",
                    "params": {
                        "textDocument": document(4),
                        "contentChanges": [{ "text": BROKEN }],
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didChange",
                    "params": {
                        "textDocument": { "uri": uri },
                        "contentChanges": [{ "text": BROKEN }],
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "textDocument/formatting",
                    "params": { "textDocument": { "uri": uri } },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "method": "textDocument/didChange",
                    "params": {
                        "textDocument": document(5),
                        "contentChanges": [{ "text": BROKEN }],
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "textDocument/formatting",
                    "params": { "textDocument": { "uri": uri } },
                }),
            ],
            &bye(),
        ]));

        assert_eq!(reply(&out, 2)["error"]["code"], -32002);
        assert_eq!(reply(&out, 20)["error"]["code"], -32600);
        assert_eq!(reply(&out, 3)["result"][0]["newText"], PROGRAM);
        assert_eq!(reply(&out, 4)["result"][0]["newText"], BROKEN);
        let rejected: Vec<_> = out
            .iter()
            .filter(|message| message["method"] == "window/showMessage")
            .collect();
        assert_eq!(rejected.len(), 3, "{rejected:?}");
        let latest = out
            .iter()
            .rfind(|message| message["method"] == "textDocument/publishDiagnostics")
            .expect("latest diagnostics");
        assert_eq!(latest["params"]["version"], 5);
    }

    #[test]
    fn a_header_with_no_length_is_an_error_not_a_disappearance() {
        let mut input = b"X-Nonsense: 1\r\n\r\n".to_vec();
        input.extend_from_slice(&frame(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &bye(),
        ])));
        let (out, ok) = talk_raw(&input);
        assert!(ok);
        assert_eq!(out[0]["error"]["code"], json!(-32700));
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
        let (out, ok) = talk_raw(&input);
        assert!(ok);
        assert_eq!(
            out.len(),
            1,
            "the ambiguous body was interpreted as another frame"
        );
        assert_eq!(out[0]["error"]["code"], json!(-32700));
        assert!(
            out[0]["error"]["message"]
                .as_str()
                .is_some_and(|message| message.contains("ambiguous")),
            "{}",
            out[0]
        );
    }

    #[test]
    fn equal_duplicate_lengths_are_invalid_but_have_one_boundary() {
        let mut input = Cursor::new(
            b"Content-Length: 2\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
        );
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 64, 128),
            super::Frame::Malformed(message) if message.contains("more than one")
        ));
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 64, 128),
            super::Frame::Message(message) if message == json!({})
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
            let bytes =
                format!("{header}Content-Length: 2\r\n\r\n{{}}Content-Length: 2\r\n\r\n{{}}");
            let mut input = Cursor::new(bytes.into_bytes());
            assert!(matches!(
                super::read_message_with_limits(&mut input, 8, 256, 512),
                super::Frame::Malformed(message) if message.contains(expected)
            ));
            assert!(matches!(
                super::read_message_with_limits(&mut input, 8, 256, 512),
                super::Frame::Message(message) if message == json!({})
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
                super::read_message_with_limits(&mut input, 8, 256, 512),
                super::Frame::Message(message) if message == json!({})
            ));
        }
    }

    #[test]
    fn lsp_header_lines_require_crlf_without_losing_the_next_frame() {
        let mut input = Cursor::new(b"Content-Length: 2\n\n{}Content-Length: 2\r\n\r\n{}".to_vec());
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 256, 512),
            super::Frame::Malformed(message) if message.contains("CRLF")
        ));
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 256, 512),
            super::Frame::Message(message) if message == json!({})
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
            super::read_message_with_limits(
                &mut input,
                crate::wire::MAX_MESSAGE_BYTES,
                64,
                128,
            ),
            super::Frame::Unrecoverable(message) if message.contains("transport limit")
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
                super::read_message_with_limits(
                    &mut input,
                    crate::wire::MAX_MESSAGE_BYTES,
                    64,
                    256,
                ),
                super::Frame::Unrecoverable(message) if message.contains("transport limit")
            ));
            assert_eq!(input.position() as usize, prefix.len());
        }
    }

    #[test]
    fn an_oversized_body_is_discarded_before_the_next_frame() {
        let mut input =
            Cursor::new(b"Content-Length: 5\r\n\r\n12345Content-Length: 2\r\n\r\n{}".to_vec());
        assert!(matches!(
            super::read_message_with_limits(&mut input, 4, 32, 64),
            super::Frame::Malformed(message) if message.contains("4-byte limit")
        ));
        assert!(matches!(
            super::read_message_with_limits(&mut input, 4, 32, 64),
            super::Frame::Message(message) if message == json!({})
        ));
    }

    #[test]
    fn oversized_headers_are_drained_using_their_declared_body_length() {
        let mut input = Cursor::new(
            b"X: 1234567890\r\nContent-Length: 2\r\n\r\n{}Content-Length: 2\r\n\r\n{}".to_vec(),
        );
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 32, 21),
            super::Frame::Malformed(message) if message.contains("headers exceed")
        ));
        assert!(matches!(
            super::read_message_with_limits(&mut input, 8, 32, 21),
            super::Frame::Message(message) if message == json!({})
        ));
    }

    #[test]
    fn shutdown_closes_the_door_and_exit_needs_it() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "id": 2, "method": "shutdown", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/hover", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "method": "exit", "params": {} })],
        ]));
        assert_eq!(reply(&out, 3)["error"]["code"], json!(-32600));

        // Exiting without a shutdown is a failure, as LSP requires.
        let (_, ok) = talk_raw(&frame(&[
            json!({ "jsonrpc": "2.0", "method": "exit", "params": {} }),
        ]));
        assert!(!ok);
    }

    #[test]
    fn file_uris_convert_to_paths_strictly() {
        assert_eq!(
            super::from_uri("file:///home/u/c.wzi").unwrap(),
            "/home/u/c.wzi"
        );
        assert_eq!(super::to_uri("/home/u/c.wzi"), "file:///home/u/c.wzi");
        assert_eq!(
            super::from_uri("file://LOCALHOST/home/a%20b.wzi").unwrap(),
            "/home/a b.wzi"
        );
        assert_eq!(
            super::from_uri("file://local%68ost/home/a%20b.wzi").unwrap(),
            "/home/a b.wzi"
        );
        assert_eq!(
            super::to_uri(&super::from_uri("untitled:Untitled%201").unwrap()),
            "untitled:Untitled%201"
        );
        assert_eq!(
            super::to_uri(&super::from_uri("vscode-notebook-cell:/Book/Cell%201").unwrap()),
            "vscode-notebook-cell:/Book/Cell%201"
        );
        assert_eq!(
            super::from_uri("FILE:///home/a%20b/c.wzi").unwrap(),
            "/home/a b/c.wzi"
        );
        assert_eq!(
            super::from_uri("file:/home/u/c.wzi").unwrap(),
            "/home/u/c.wzi"
        );
        if cfg!(windows) {
            assert_eq!(
                super::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
                "C:/a b/c.wzi"
            );
            assert_eq!(super::to_uri("C:/a b/c.wzi"), "file:///C:/a%20b/c.wzi");
            assert_eq!(
                super::from_uri("file://server/share/a%20b.wzi").unwrap(),
                "//server/share/a b.wzi"
            );
            assert_eq!(
                super::to_uri(r"\\server\share\a b.wzi"),
                "file://server/share/a%20b.wzi"
            );
            assert!(super::from_uri("file:///C:/a%5Cb.wzi").is_err());
        } else {
            assert_eq!(
                super::from_uri("file:///C:/a%20b/c.wzi").unwrap(),
                "/C:/a b/c.wzi"
            );
            assert!(super::from_uri("file://server/share/a%20b.wzi").is_err());
            assert_eq!(super::to_uri(r"/tmp/a\b.wzi"), "file:///tmp/a%5Cb.wzi");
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
        ] {
            assert!(super::from_uri(uri).is_err(), "accepted {uri}");
        }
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
        let out = talk(&script(&[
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
        let published: Vec<&Value> = out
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
        let changes = reply(&out, 2)["result"][0]["edit"]["changes"]
            .as_object()
            .expect("code-action changes")
            .clone();
        assert!(changes.contains_key(&uri), "{changes:?}");
    }

    #[test]
    fn malformed_document_uris_are_visible_and_never_opened() {
        let out = talk(&script(&[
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
        let errors: Vec<&Value> = out
            .iter()
            .filter(|message| message["method"] == "window/showMessage")
            .collect();
        assert_eq!(reply(&out, 1)["error"]["code"], -32602);
        assert!(
            reply(&out, 1)["error"]["message"]
                .as_str()
                .is_some_and(|text| text.contains("percent escape"))
        );
        assert!(reply(&out, 2)["result"].is_object());
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors.iter().any(|message| {
            message["params"]["message"]
                .as_str()
                .is_some_and(|text| text.contains("valid UTF-8"))
        }));
        assert!(
            !out.iter()
                .any(|message| message["method"] == "textDocument/publishDiagnostics")
        );
    }

    #[test]
    fn malformed_positions_are_invalid_params_not_line_zero() {
        let path = scratch("lsp_bad_position.wzi", PROGRAM);
        let document = json!({ "uri": to_uri(&path) });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0",
                    "id": 2,
                    "method": "textDocument/hover",
                    "params": { "textDocument": document },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 3,
                    "method": "textDocument/definition",
                    "params": {
                        "textDocument": document,
                        "position": { "line": 4_294_967_296_u64, "character": 0 },
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 4,
                    "method": "textDocument/completion",
                    "params": {
                        "textDocument": document,
                        "position": { "line": 0, "character": -1 },
                    },
                }),
                json!({
                    "jsonrpc": "2.0",
                    "id": 5,
                    "method": "textDocument/codeAction",
                    "params": {
                        "textDocument": document,
                        "range": {
                            "start": { "line": 0, "character": 0 },
                            "end": { "line": 4_294_967_296_u64, "character": 0 },
                        },
                    },
                }),
            ],
            &bye(),
        ]));
        for id in 2..=5 {
            assert_eq!(reply(&out, id)["error"]["code"], -32602, "request {id}");
        }
    }

    #[test]
    fn a_virtual_document_keeps_its_uri_and_has_no_filename_diagnostic() {
        let uri = "untitled:Untitled%201";
        let out = talk(&script(&[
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
        let publish = out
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

    #[test]
    fn initialize_accepts_a_workspace_folder_when_legacy_roots_are_absent() {
        let expected = if cfg!(windows) { "C:/a b" } else { "/C:/a b" };
        assert_eq!(
            super::root_path(&json!({
                "rootUri": null,
                "rootPath": null,
                "workspaceFolders": [{ "uri": "file:///C:/a%20b", "name": "a b" }],
            })),
            Ok(Some(expected.to_string()))
        );
    }

    #[test]
    fn hover_completion_and_definition_answer() {
        let path = scratch("lsp_queries.wzi", PROGRAM);
        let document = json!({ "uri": to_uri(&path) });
        let out = talk(&script(&[
            &opened(&path, PROGRAM),
            &[
                json!({
                    "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover",
                    "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 3, "method": "textDocument/definition",
                    "params": { "textDocument": document, "position": { "line": 5, "character": 17 } },
                }),
                json!({
                    "jsonrpc": "2.0", "id": 4, "method": "textDocument/completion",
                    "params": { "textDocument": document, "position": { "line": 6, "character": 10 } },
                }),
            ],
            &bye(),
        ]));
        let hover = reply(&out, 2)["result"]["contents"]["value"]
            .as_str()
            .expect("hover text")
            .to_string();
        assert!(hover.contains("fn double"), "{hover}");
        assert!(hover.contains("fn(Int) -> Int"), "{hover}");
        assert_eq!(reply(&out, 3)["result"]["range"]["start"]["line"], json!(0));
        let items = reply(&out, 4)["result"]["items"]
            .as_array()
            .expect("items")
            .clone();
        assert!(items.iter().any(|item| item["label"] == json!("total")));
        assert!(items.iter().any(|item| item["label"] == json!("double")));
    }

    #[test]
    fn completion_puts_what_would_fit_first() {
        // A cursor is a hole, so completion knows the type that belongs here
        // and offers what already has it before anything else, and the file
        // does not have to parse for that to work.
        const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";
        let path = scratch("lsp_fits.wzi", HALF);
        let out = talk(&script(&[
            &opened(&path, HALF),
            &[json!({
                "jsonrpc": "2.0", "id": 2, "method": "textDocument/completion",
                "params": {
                    "textDocument": { "uri": to_uri(&path) },
                    "position": { "line": 11, "character": 21 },
                },
            })],
            &bye(),
        ]));
        let items = reply(&out, 2)["result"]["items"]
            .as_array()
            .expect("items")
            .clone();
        let mut ranked: Vec<(&str, &str)> = items
            .iter()
            .map(|item| {
                (
                    item["sortText"].as_str().unwrap_or(""),
                    item["label"].as_str().unwrap_or(""),
                )
            })
            .collect();
        ranked.sort();
        let best: Vec<&str> = ranked.iter().take(2).map(|(_, name)| *name).collect();
        assert!(best.contains(&"n"), "{ranked:?}");
        assert!(
            !best.contains(&"s") && !best.contains(&"label"),
            "a String does not fit an Int: {ranked:?}"
        );
        assert!(
            items.iter().all(|item| item.get("preselect").is_none()),
            "a baseline client did not advertise preselect support: {items:?}"
        );
    }

    #[test]
    fn an_unknown_method_is_an_error_not_a_hang() {
        let out = talk(&script(&[
            &[json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} })],
            &[json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} })],
            &[
                json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/nonsense", "params": {} }),
            ],
            &bye(),
        ]));
        assert_eq!(reply(&out, 2)["error"]["code"], json!(-32601));
    }
}
