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

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
use wizc::api::RetireWithRequest;
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};

use crate::queries::{QueryError, Service, prepare_query_error, request_error};

#[path = "lsp/documents.rs"]
mod documents;
#[path = "lsp/features.rs"]
mod features;
#[path = "lsp/identity.rs"]
mod identity;
#[path = "lsp/metering.rs"]
mod metering;
#[path = "lsp/protocol.rs"]
mod protocol;
#[path = "lsp/transport.rs"]
mod transport;

use documents::{
    DocumentChange, DocumentState, copy_document_maps, insert_text_entry, insert_version_entry,
    prepare_documents, publish, remove_entry,
};
use features::{
    CompletionOwners, FormattedDocument, code_actions, completion_items, definition_location,
    fitting, formatted_edit, lsp_position, member_context, prefix_at, rename_at, selected_position,
    workspace_edit,
};
use identity::{
    document_version_with_request, document_with_request, root_path_with_request,
    version_key_with_request,
};
use metering::request_size;
use protocol::{
    ClientCapabilities, CodeAction, CompletionReply, HoverReply, HoverText, MarkupContent,
    initialize_result,
};
use transport::{
    Cancellations, Frame, MessageParts, Notification, ShowMessage, error, message_parts,
    notification_method, prepare_json, prepare_reply, publish_notification_failure,
    publish_query_failed, publish_query_request_failed, publish_reply, publish_request_failed,
    publish_temporary_reply, read_frames, reply, request_method, show_error,
    write_prepared_message,
};

#[cfg(test)]
pub(crate) fn run(
    input: impl BufRead + Send + 'static,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, out)
}

pub(crate) fn run_with_profile(
    profile: CompilerProfile,
    input: impl BufRead + Send + 'static,
    out: &mut dyn Write,
) -> std::io::Result<()> {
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
            Frame::Message(message, _) => message,
            Frame::Eof => return Ok(()),
            // A bad frame is not a reason to vanish: an editor cannot tell a
            // crashed server from a quiet one.
            Frame::Malformed(why) => {
                error(out, Value::Null, -32700, &why)?;
                continue;
            }
            Frame::Unrecoverable(why) => {
                error(out, Value::Null, -32700, &why)?;
                return Ok(());
            }
            Frame::Overloaded => {
                error(
                    out,
                    Value::Null,
                    -32000,
                    "the LSP request backlog limit was exceeded",
                )?;
                return Ok(());
            }
            Frame::Io(error) => return Err(error),
        };
        let MessageParts { id, method, params } = match message_parts(message) {
            Ok(parts) => parts,
            Err(failure) => {
                error(out, failure.id, failure.code, failure.message)?;
                continue;
            }
        };
        let queued = id.as_ref().map(|id| cancellations.queued(id));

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

        let request = CompilerRequest::new(profile);
        let _in_flight = match queued {
            Some(queued) => match queued.begin(request.cancel_handle()) {
                Ok(in_flight) => Some(in_flight),
                Err(()) => {
                    error(
                        out,
                        id.clone().unwrap_or(Value::Null),
                        -32800,
                        "the request was cancelled",
                    )?;
                    continue;
                }
            },
            None => None,
        };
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
                let capabilities =
                    match ClientCapabilities::from_initialize_with_request(&request, &params) {
                        Ok(capabilities) => capabilities,
                        Err(error) => {
                            publish_query_failed(out, &request, id, error)?;
                            continue;
                        }
                    };
                let root = match root_path_with_request(&request, &params) {
                    Ok(root) => root,
                    Err(error) => {
                        publish_query_failed(out, &request, id, error)?;
                        continue;
                    }
                };
                let result = initialize_result(capabilities);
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
                    Err(error) => publish_query_request_failed(out, &request, id, error)?,
                }
            }
            "initialized" => {
                if client_initialized {
                    publish_notification_failure(
                        out,
                        &request,
                        "client initialization failed",
                        request_error(
                            &request,
                            format_args!("the client sent `initialized` more than once"),
                        ),
                    )?;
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
                reply(out, id, ())?;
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
                let (uri, path) = match document_with_request(&request, &params) {
                    Ok(document) => document,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not opened",
                            failure,
                        )?;
                        continue;
                    }
                };
                let Some(text) = params.pointer("/textDocument/text").and_then(Value::as_str)
                else {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not opened",
                        request_error(&request, format_args!("didOpen needs textDocument.text")),
                    )?;
                    continue;
                };
                if !params
                    .pointer("/textDocument/languageId")
                    .is_some_and(Value::is_string)
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not opened",
                        request_error(
                            &request,
                            format_args!("didOpen needs textDocument.languageId"),
                        ),
                    )?;
                    continue;
                }
                let version = match document_version_with_request(&request, &params) {
                    Ok(version) => version,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not opened",
                            failure,
                        )?;
                        continue;
                    }
                };
                let key = match version_key_with_request(&request, &path) {
                    Ok(key) => key,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not opened",
                            failure,
                        )?;
                        continue;
                    }
                };
                if let Err(failure) =
                    request_size(&request, key.len()).and_then(|length| request.lookup(length))
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not opened",
                        QueryError::Compiler(failure),
                    )?;
                    continue;
                }
                if versions.contains_key(&key) {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not opened",
                        request_error(&request, format_args!("it is already open")),
                    )?;
                    continue;
                }
                let next = (|| {
                    let mut staged = copy_document_maps(&request, &document_uris, &versions)?;
                    insert_text_entry(
                        &request,
                        &mut staged,
                        request.copy_temporary_text(&key)?,
                        uri,
                    )?;
                    insert_version_entry(&request, &mut staged, key, version)?;
                    Ok::<_, QueryError>(staged)
                })();
                let prepared = next.and_then(|staged| {
                    prepare_documents(
                        &request,
                        &mut service,
                        DocumentChange::Open {
                            file: &path,
                            source: text,
                        },
                        staged,
                        DocumentState::new(&document_uris, &versions, &published_uris),
                    )
                });
                match prepared {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(failure) => publish_notification_failure(
                        out,
                        &request,
                        "document reload failed",
                        failure,
                    )?,
                }
            }
            "textDocument/didChange" => {
                let (_, path) = match document_with_request(&request, &params) {
                    Ok(document) => document,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not changed",
                            failure,
                        )?;
                        continue;
                    }
                };
                let key = match version_key_with_request(&request, &path) {
                    Ok(key) => key,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not changed",
                            failure,
                        )?;
                        continue;
                    }
                };
                if let Err(failure) =
                    request_size(&request, key.len()).and_then(|length| request.lookup(length))
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not changed",
                        QueryError::Compiler(failure),
                    )?;
                    continue;
                }
                let Some(current_version) = versions.get(&key).copied() else {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not changed",
                        request_error(&request, format_args!("it is not open")),
                    )?;
                    continue;
                };
                let version = match document_version_with_request(&request, &params) {
                    Ok(version) => version,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not changed",
                            failure,
                        )?;
                        continue;
                    }
                };
                if version <= current_version {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not changed",
                        request_error(
                            &request,
                            format_args!("version {version} does not follow {current_version}"),
                        ),
                    )?;
                    continue;
                }
                // Full sync makes an empty change list a no-op. Every event
                // must be a complete replacement; if there are several, the
                // last is the state the client finished with.
                let Some(changes) = params.get("contentChanges").and_then(Value::as_array) else {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not changed",
                        request_error(&request, format_args!("didChange needs contentChanges")),
                    )?;
                    continue;
                };
                if changes.is_empty() {
                    let next = (|| {
                        let mut staged = copy_document_maps(&request, &document_uris, &versions)?;
                        insert_version_entry(&request, &mut staged, key, version)?;
                        Ok::<_, QueryError>(staged)
                    })();
                    let prepared = next.and_then(|staged| {
                        prepare_documents(
                            &request,
                            &mut service,
                            DocumentChange::Unchanged,
                            staged,
                            DocumentState::new(&document_uris, &versions, &published_uris),
                        )
                    });
                    match prepared {
                        Ok(prepared) => prepared.commit(
                            out,
                            &mut document_uris,
                            &mut versions,
                            &mut published_uris,
                        )?,
                        Err(failure) => publish_notification_failure(
                            out,
                            &request,
                            "diagnostics were not published",
                            failure,
                        )?,
                    }
                    continue;
                }
                let mut invalid_change = None;
                for change in changes {
                    if let Err(failure) = request.work(1) {
                        invalid_change = Some(QueryError::Compiler(failure));
                        break;
                    }
                    if change.get("range").is_some() || !change["text"].is_string() {
                        invalid_change = Some(request_error(
                            &request,
                            format_args!("the server accepts only full-document changes"),
                        ));
                        break;
                    }
                }
                if let Some(failure) = invalid_change {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not changed",
                        failure,
                    )?;
                    continue;
                }
                let text = changes
                    .last()
                    .and_then(|change| change["text"].as_str())
                    .expect("validated full-document change");
                let next = (|| {
                    let mut staged = copy_document_maps(&request, &document_uris, &versions)?;
                    insert_version_entry(&request, &mut staged, key, version)?;
                    Ok::<_, QueryError>(staged)
                })();
                let prepared = next.and_then(|staged| {
                    prepare_documents(
                        &request,
                        &mut service,
                        DocumentChange::Open {
                            file: &path,
                            source: text,
                        },
                        staged,
                        DocumentState::new(&document_uris, &versions, &published_uris),
                    )
                });
                match prepared {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(failure) => publish_notification_failure(
                        out,
                        &request,
                        "document reload failed",
                        failure,
                    )?,
                }
            }
            "textDocument/didSave" => {
                let (_, path) = match document_with_request(&request, &params) {
                    Ok(document) => document,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not saved",
                            failure,
                        )?;
                        continue;
                    }
                };
                let key = match version_key_with_request(&request, &path) {
                    Ok(key) => key,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not saved",
                            failure,
                        )?;
                        continue;
                    }
                };
                if let Err(failure) =
                    request_size(&request, key.len()).and_then(|length| request.lookup(length))
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not saved",
                        QueryError::Compiler(failure),
                    )?;
                    continue;
                }
                if !versions.contains_key(&key) {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not saved",
                        request_error(&request, format_args!("it is not open")),
                    )?;
                    continue;
                }
                let change = match params.get("text") {
                    Some(Value::String(text)) => DocumentChange::Open {
                        file: &path,
                        source: text,
                    },
                    Some(_) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not saved",
                            request_error(&request, format_args!("text must be a string")),
                        )?;
                        continue;
                    }
                    None => DocumentChange::Unchanged,
                };
                let copied = copy_document_maps(&request, &document_uris, &versions);
                let prepared = copied.and_then(|staged| {
                    prepare_documents(
                        &request,
                        &mut service,
                        change,
                        staged,
                        DocumentState::new(&document_uris, &versions, &published_uris),
                    )
                });
                match prepared {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(failure) => publish_notification_failure(
                        out,
                        &request,
                        "document save reload failed",
                        failure,
                    )?,
                }
            }
            "textDocument/didClose" => {
                let (_, path) = match document_with_request(&request, &params) {
                    Ok(document) => document,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not closed",
                            failure,
                        )?;
                        continue;
                    }
                };
                let key = match version_key_with_request(&request, &path) {
                    Ok(key) => key,
                    Err(failure) => {
                        publish_notification_failure(
                            out,
                            &request,
                            "document was not closed",
                            failure,
                        )?;
                        continue;
                    }
                };
                if let Err(failure) =
                    request_size(&request, key.len()).and_then(|length| request.lookup(length))
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not closed",
                        QueryError::Compiler(failure),
                    )?;
                    continue;
                }
                if !versions.contains_key(&key) {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not closed",
                        request_error(&request, format_args!("it is not open")),
                    )?;
                    continue;
                }
                if let Err(failure) =
                    request_size(&request, key.len()).and_then(|length| request.lookup(length))
                {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not closed",
                        QueryError::Compiler(failure),
                    )?;
                    continue;
                }
                if !document_uris.contains_key(&key) {
                    publish_notification_failure(
                        out,
                        &request,
                        "document was not closed",
                        request_error(&request, format_args!("its open URI is missing")),
                    )?;
                    continue;
                }
                let next = (|| {
                    let mut staged = copy_document_maps(&request, &document_uris, &versions)?;
                    remove_entry(
                        &request,
                        &mut staged.document_uris,
                        &mut staged.precharged_entries,
                        &key,
                    )?;
                    remove_entry(
                        &request,
                        &mut staged.versions,
                        &mut staged.precharged_entries,
                        &key,
                    )?;
                    Ok::<_, QueryError>(staged)
                })();
                let prepared = next.and_then(|staged| {
                    prepare_documents(
                        &request,
                        &mut service,
                        DocumentChange::Close { file: &path },
                        staged,
                        DocumentState::new(&document_uris, &versions, &published_uris),
                    )
                });
                match prepared {
                    Ok(prepared) => prepared.commit(
                        out,
                        &mut document_uris,
                        &mut versions,
                        &mut published_uris,
                    )?,
                    Err(failure) => publish_notification_failure(
                        out,
                        &request,
                        "document close failed",
                        failure,
                    )?,
                }
            }
            "textDocument/hover" => {
                let position = match lsp_position(&request, &params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_query_failed(out, &request, id, message)?;
                        continue;
                    }
                };
                let hover = selected_position(&request, &service, &position).and_then(
                    |(session, offset)| {
                        session
                            .hover_with_request(&request, &position.path, offset)
                            .map_err(QueryError::from)
                    },
                );
                match hover {
                    Ok(None) => publish_reply(out, &request, id, ())?,
                    Ok(Some(hover)) => {
                        publish_temporary_reply(out, &request, id, hover, |hover, id| {
                            prepare_reply(
                                &request,
                                id,
                                &HoverReply {
                                    contents: MarkupContent {
                                        kind: "markdown",
                                        value: HoverText(hover),
                                    },
                                },
                            )
                        })?
                    }
                    Err(message) => publish_query_failed(out, &request, id, message)?,
                }
            }
            "textDocument/definition" => {
                let position = match lsp_position(&request, &params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_query_failed(out, &request, id, message)?;
                        continue;
                    }
                };
                let definition = selected_position(&request, &service, &position).and_then(
                    |(session, offset)| {
                        session
                            .definition_with_request(&request, &position.path, offset)
                            .map_err(QueryError::from)
                    },
                );
                match definition {
                    Ok(None) => publish_reply(out, &request, id, ())?,
                    Ok(Some(location)) => {
                        publish_temporary_reply(out, &request, id, location, |location, id| {
                            let reply =
                                definition_location(&request, &service, &document_uris, location)?;
                            prepare_reply(&request, id, &reply)
                        })?
                    }
                    Err(message) => publish_query_failed(out, &request, id, message)?,
                }
            }
            "textDocument/rename" => match rename_at(&request, &service, &params) {
                Ok(change) => publish_temporary_reply(out, &request, id, change, |change, id| {
                    let edit = workspace_edit(
                        &request,
                        &service,
                        &versions,
                        &document_uris,
                        client_capabilities,
                        change,
                    )?;
                    prepare_reply(&request, id, &edit)
                })?,
                Err(message) => publish_query_failed(out, &request, id, message)?,
            },
            "textDocument/completion" => {
                let position = match lsp_position(&request, &params) {
                    Ok(position) => position,
                    Err(message) => {
                        publish_query_failed(out, &request, id, message)?;
                        continue;
                    }
                };
                // After a `.`, offer only what can follow it; everywhere else,
                // offer everything nameable. A real member position may have
                // no legal candidates, which is distinct from being elsewhere.
                let member_context = match member_context(&request, &service, &position) {
                    Ok(context) => context,
                    Err(message) => {
                        publish_query_failed(out, &request, id, message)?;
                        continue;
                    }
                };
                let mut owners = if let Some(symbols) = member_context {
                    CompletionOwners {
                        symbols,
                        ranked: Vec::new(),
                        prefix: None,
                    }
                } else {
                    // Away from a dot, the compiler already knows what belongs
                    // here (a cursor is a hole) so what would fit sorts first.
                    let ranked = match fitting(&request, &service, &position) {
                        Ok(ranked) => ranked,
                        Err(message) => {
                            publish_query_request_failed(out, &request, id, message)?;
                            continue;
                        }
                    };
                    let symbols = selected_position(&request, &service, &position).and_then(
                        |(session, offset)| {
                            session
                                .symbols_with_request(&request, &position.path, offset)
                                .map_err(QueryError::from)
                        },
                    );
                    let symbols = match symbols {
                        Ok(symbols) => symbols,
                        Err(message) => {
                            let failure = match ranked.retire_with_request(&request) {
                                Ok(()) => message,
                                Err(error) => QueryError::Compiler(error),
                            };
                            publish_query_request_failed(out, &request, id, failure)?;
                            continue;
                        }
                    };
                    CompletionOwners {
                        symbols,
                        ranked,
                        prefix: None,
                    }
                };
                let prefix = if client_capabilities.prefix_typability {
                    prefix_at(&request, &service, &position)
                } else {
                    Ok(None)
                };
                match prefix {
                    Ok(prefix) => owners.prefix = prefix,
                    Err(message) => {
                        let failure = match owners.retire_with_request(&request) {
                            Ok(()) => message,
                            Err(error) => QueryError::Compiler(error),
                        };
                        publish_query_request_failed(out, &request, id, failure)?;
                        continue;
                    }
                }
                publish_temporary_reply(out, &request, id, owners, |owners, id| {
                    let items = completion_items(
                        &request,
                        &owners.symbols,
                        &owners.ranked,
                        client_capabilities,
                    )?;
                    prepare_reply(
                        &request,
                        id,
                        &CompletionReply {
                            is_incomplete: false,
                            items: &items,
                            prefix_typability: owners.prefix.as_ref(),
                        },
                    )
                })?;
            }
            "textDocument/codeAction" => {
                if !client_capabilities.code_action_literals {
                    publish_reply(out, &request, id, &[] as &[CodeAction])?;
                    continue;
                }
                // A `MachineApplicable` fix-it is a code action: this is how
                // `wzi fix`'s repairs reach the editor.
                match code_actions(&request, &service, &document_uris, &params) {
                    Ok(actions) => publish_reply(out, &request, id, &actions)?,
                    Err(message) => publish_query_failed(out, &request, id, message)?,
                }
            }
            "textDocument/formatting" => {
                let path = match document_with_request(&request, &params) {
                    Ok((_, path)) => path,
                    Err(message) => {
                        publish_query_failed(out, &request, id, message)?;
                        continue;
                    }
                };
                let formatted = service.for_file_with_request(&request, &path).and_then(
                    |session| match session.format_with_request(&request, &path) {
                        Ok(Some(text)) => Ok(FormattedDocument::Text(text)),
                        Ok(None) => Ok(FormattedDocument::Missing),
                        Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                            Ok(FormattedDocument::Diagnostics(diagnostics))
                        }
                        Err(wizc::fmt::FormatError::Compiler(error)) => {
                            Err(QueryError::Compiler(error))
                        }
                    },
                );
                match formatted {
                    Ok(FormattedDocument::Text(text)) => {
                        publish_temporary_reply(out, &request, id, text, |text, id| {
                            let edit = formatted_edit(&request, &service, &path, text)?;
                            prepare_reply(&request, id, &[edit])
                        })?
                    }
                    Ok(FormattedDocument::Missing) => publish_request_failed(
                        out,
                        &request,
                        id,
                        "the formatted document is not open",
                    )?,
                    Ok(FormattedDocument::Diagnostics(diagnostics)) => {
                        publish_temporary_reply(out, &request, id, diagnostics, |_, id| {
                            prepare_reply(&request, id, &())
                        })?
                    }
                    Err(message) => publish_query_request_failed(out, &request, id, message)?,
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

fn prepare_initialize<T: Serialize + ?Sized>(
    request: &CompilerRequest,
    service: &mut Service,
    root: Option<&str>,
    id: Option<&Value>,
    result: &T,
) -> Result<(Option<String>, Option<String>), QueryError> {
    let warning = if let Some(root) = root {
        match service.open_project_recoverable_prepared_with_request(request, root, |_| {
            prepare_reply(request, id, result)
        }) {
            Ok(body) => return Ok((body, None)),
            Err(error @ QueryError::Compiler(CompilerError::Load(_))) => {
                Some(prepare_query_error(request, error, |error| {
                    let message = request.format_temporary_text(format_args!(
                        "Wizzy: workspace was not loaded: {error}"
                    ))?;
                    let prepared = prepare_json(
                        request,
                        &Notification {
                            jsonrpc: "2.0",
                            method: "window/showMessage",
                            params: &ShowMessage {
                                message: &message,
                                kind: 1,
                            },
                        },
                    )
                    .map_err(QueryError::from);
                    message
                        .retire_with_request(request)
                        .map_err(QueryError::from)
                        .and(prepared)
                })?)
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

#[cfg(test)]
#[path = "lsp/tests.rs"]
mod tests;
