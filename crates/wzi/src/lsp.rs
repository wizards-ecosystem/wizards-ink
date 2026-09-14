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
use std::sync::{Arc, mpsc};

use serde::Serialize;
use serde_json::Value;
use wizc::api::{FileDiagnostic, RetireWithRequest, SourcePositions};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Severity;

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};
use crate::queries::{QueryError, Service, WorkspaceView, prepare_query_error, request_error};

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

use features::{
    CompletionOwners, FormattedDocument, code_actions, completion_items, definition_location,
    fitting, formatted_edit, lsp_position, member_context, rename_at, selected_position,
    workspace_edit,
};
use identity::{
    document_version_with_request, document_with_request, root_path_with_request,
    to_uri_with_request, version_key_with_request,
};
use metering::{
    admit_temporary_lsp_collection, admit_temporary_lsp_scalar,
    charge_lsp_collection_retirement_walk, charge_owned_text_retirement_walk, request_capacity,
    request_size, request_work_sum, retire_source_positions,
};
use protocol::{
    ClientCapabilities, CodeAction, CompletionReply, DiagnosticPublication, EmptyDiagnostics,
    HoverReply, HoverText, LspDiagnostic, MarkupContent, Range, initialize_result,
};
use transport::{
    Cancellations, Frame, MessageParts, Notification, ShowMessage, error, message_parts,
    notification_method, prepare_json, prepare_reply, publish_notification_failure,
    publish_query_failed, publish_query_request_failed, publish_reply, publish_request_failed,
    publish_temporary_reply, read_frames, reply, request_method, show_error,
    write_prepared_message,
};

fn charge_diagnostic_publications_retirement_walk(
    request: &CompilerRequest,
    publications: &[(String, DiagnosticPublication<'_>)],
) -> Result<(), CompilerError> {
    charge_lsp_collection_retirement_walk(request, publications.len())?;
    for (key, publication) in publications {
        charge_owned_text_retirement_walk(request, key)?;
        charge_lsp_collection_retirement_walk(request, publication.diagnostics.len())?;
        charge_owned_text_retirement_walk(request, &publication.uri)?;
    }
    Ok(())
}

#[cfg(test)]
pub fn run(input: impl BufRead + Send + 'static, out: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, out)
}

pub fn run_with_profile(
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

        let request = CompilerRequest::new(profile);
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
                let owners = if let Some(symbols) = member_context {
                    CompletionOwners {
                        symbols,
                        ranked: Vec::new(),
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
                    CompletionOwners { symbols, ranked }
                };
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

#[derive(Clone, Copy)]
struct DocumentState<'a> {
    document_uris: &'a HashMap<String, String>,
    versions: &'a HashMap<String, i64>,
    published_uris: &'a HashMap<String, String>,
}

impl<'a> DocumentState<'a> {
    fn new(
        document_uris: &'a HashMap<String, String>,
        versions: &'a HashMap<String, i64>,
        published_uris: &'a HashMap<String, String>,
    ) -> Self {
        Self {
            document_uris,
            versions,
            published_uris,
        }
    }
}

struct StagedDocumentMaps {
    document_uris: HashMap<String, String>,
    uri_capacity: u64,
    versions: HashMap<String, i64>,
    version_capacity: u64,
    precharged_entries: usize,
}

fn copy_document_maps(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
) -> Result<StagedDocumentMaps, QueryError> {
    let precharged_entries = document_entry_count(request, document_uris.len(), versions.len(), 0)?;
    precharge_document_entry_retirement(request, precharged_entries)?;
    admit_temporary_lsp_collection(request)?;
    let mut copied_uris = HashMap::new();
    let mut uri_capacity = 0;
    request.reserve_map(&mut copied_uris, &mut uri_capacity, document_uris.len())?;
    for (key, uri) in document_uris {
        request.work(1)?;
        let key = request.copy_text(key)?;
        let uri = request.copy_text(uri)?;
        request.lookup(request_size(request, key.len())?)?;
        request.nodes(1)?;
        copied_uris.insert(key, uri);
    }
    admit_temporary_lsp_collection(request)?;
    let mut copied_versions = HashMap::new();
    let mut version_capacity = 0;
    request.reserve_map(&mut copied_versions, &mut version_capacity, versions.len())?;
    for (key, version) in versions {
        request.work(1)?;
        let key = request.copy_text(key)?;
        request.lookup(request_size(request, key.len())?)?;
        request.nodes(1)?;
        copied_versions.insert(key, *version);
    }
    Ok(StagedDocumentMaps {
        document_uris: copied_uris,
        uri_capacity,
        versions: copied_versions,
        version_capacity,
        precharged_entries,
    })
}

fn insert_text_entry(
    request: &CompilerRequest,
    staged: &mut StagedDocumentMaps,
    key: String,
    value: String,
) -> Result<(), QueryError> {
    precharge_document_entry_retirement(request, 1)?;
    request.lookup(request_size(request, key.len())?)?;
    let next_entries = if staged.document_uris.contains_key(&key) {
        None
    } else {
        let required = request_capacity(request, staged.document_uris.len(), 1)?;
        request.reserve_map(
            &mut staged.document_uris,
            &mut staged.uri_capacity,
            required,
        )?;
        request.nodes(1)?;
        Some(request_capacity(request, staged.precharged_entries, 1)?)
    };
    request.work(1)?;
    staged.document_uris.insert(key, value);
    if let Some(next_entries) = next_entries {
        staged.precharged_entries = next_entries;
    }
    Ok(())
}

fn insert_version_entry(
    request: &CompilerRequest,
    staged: &mut StagedDocumentMaps,
    key: String,
    value: i64,
) -> Result<(), QueryError> {
    precharge_document_entry_retirement(request, 1)?;
    request.lookup(request_size(request, key.len())?)?;
    let next_entries = if staged.versions.contains_key(&key) {
        None
    } else {
        let required = request_capacity(request, staged.versions.len(), 1)?;
        request.reserve_map(&mut staged.versions, &mut staged.version_capacity, required)?;
        request.nodes(1)?;
        Some(request_capacity(request, staged.precharged_entries, 1)?)
    };
    request.work(1)?;
    staged.versions.insert(key, value);
    if let Some(next_entries) = next_entries {
        staged.precharged_entries = next_entries;
    }
    Ok(())
}

fn remove_entry<V>(
    request: &CompilerRequest,
    map: &mut HashMap<String, V>,
    precharged_entries: &mut usize,
    key: &str,
) -> Result<(), QueryError> {
    let next_entries = precharged_entries
        .checked_sub(1)
        .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
    request.lookup(request_size(request, key.len())?)?;
    request.work(1)?;
    if map.remove(key).is_some() {
        *precharged_entries = next_entries;
    }
    Ok(())
}

fn document_entry_count(
    request: &CompilerRequest,
    document_uris: usize,
    versions: usize,
    published_uris: usize,
) -> Result<usize, CompilerError> {
    let documents = request_capacity(request, document_uris, versions)?;
    request_capacity(request, documents, published_uris)
}

fn precharge_document_entry_retirement(
    request: &CompilerRequest,
    count: usize,
) -> Result<(), CompilerError> {
    let mut retirement = 0;
    for _ in 0..count {
        request.work(3)?;
        retirement = request_work_sum(request, retirement, 3)?;
    }
    request.work(retirement)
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
    staged: StagedDocumentMaps,
    current: DocumentState<'_>,
) -> Result<PreparedDocuments, QueryError> {
    let StagedDocumentMaps {
        document_uris,
        versions,
        precharged_entries,
        ..
    } = staged;
    let prepare = |view: WorkspaceView<'_>| {
        prepare_publications(
            request,
            view,
            document_uris,
            versions,
            current,
            precharged_entries,
        )
    };
    match change {
        DocumentChange::Open { file, source } => {
            let source = request.copy_temporary_text(source)?;
            charge_owned_text_retirement_walk(request, &source)?;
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
    current: DocumentState<'_>,
    precharged_entries: usize,
) -> Result<PreparedDocuments, QueryError> {
    request.work(1)?;
    let found = view.diagnostics(request)?;
    let prepared = (|| {
        let publications =
            diagnostic_publications(request, view, &document_uris, &versions, &found)?;
        charge_diagnostic_publications_retirement_walk(request, &publications)?;
        let current_entries = document_entry_count(
            request,
            current.document_uris.len(),
            current.versions.len(),
            current.published_uris.len(),
        )?;
        let staged_entries = document_entry_count(
            request,
            document_uris.len(),
            versions.len(),
            publications.len(),
        )?;
        let transition_entries = current_entries.max(staged_entries);
        let additional_entries = transition_entries
            .checked_sub(precharged_entries)
            .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
        precharge_document_entry_retirement(request, additional_entries)?;
        admit_temporary_lsp_collection(request)?;
        let mut next_uris = HashMap::new();
        let mut next_uris_capacity = 0;
        request.reserve_map(&mut next_uris, &mut next_uris_capacity, publications.len())?;
        for (key, params) in &publications {
            request.work(1)?;
            let key = request.copy_text(key)?;
            let uri = request.copy_text(&params.uri)?;
            request.lookup(request_size(request, key.len())?)?;
            if next_uris.contains_key(&key) {
                return Err(request_error(
                    request,
                    format_args!("a file has more than one diagnostic publication"),
                ));
            }
            request.nodes(1)?;
            next_uris.insert(key, uri);
        }
        admit_temporary_lsp_collection(request)?;
        let mut stale_uris = Vec::new();
        let mut stale_uris_capacity = 0;
        for (key, uri) in current.published_uris {
            request.work(1)?;
            request.lookup(request_size(request, key.len())?)?;
            if next_uris.get(key) != Some(uri) {
                let uri = request.copy_temporary_text(uri)?;
                charge_owned_text_retirement_walk(request, &uri)?;
                admit_temporary_lsp_scalar(request)?;
                request.push_vec(&mut stale_uris, &mut stale_uris_capacity, uri)?;
            }
        }
        let stale_key_bytes = stale_uris.iter().try_fold(0u64, |total, uri| {
            request_work_sum(request, total, request_size(request, uri.len())?)
        })?;
        request.sort(request_size(request, stale_uris.len())?, stale_key_bytes)?;
        stale_uris.sort();
        admit_scalar_collection_owner(request)?;
        let mut bodies = Vec::new();
        let mut capacity = 0;
        let body_count = request_capacity(request, stale_uris.len(), publications.len())?;
        request.reserve_vec(&mut bodies, &mut capacity, body_count)?;
        for uri in stale_uris {
            request.work(1)?;
            admit_scalar_owner(request)?;
            let body = prepare_json(
                request,
                &Notification {
                    jsonrpc: "2.0",
                    method: "textDocument/publishDiagnostics",
                    params: &EmptyDiagnostics {
                        diagnostics: &[],
                        uri: &uri,
                    },
                },
            )?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut bodies, &mut capacity, body)?;
        }
        for (_, params) in publications {
            request.work(1)?;
            admit_scalar_owner(request)?;
            let body = prepare_json(
                request,
                &Notification {
                    jsonrpc: "2.0",
                    method: "textDocument/publishDiagnostics",
                    params: &params,
                },
            )?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut bodies, &mut capacity, body)?;
        }
        request.nodes(1)?;
        admit_scalar_owner(request)?;
        Ok(PreparedDocuments {
            document_uris,
            versions,
            published_uris: next_uris,
            bodies,
        })
    })();
    found
        .retire_with_request(request)
        .map_err(QueryError::from)
        .and(prepared)
}

fn publish(
    request: &CompilerRequest,
    service: &mut Service,
    out: &mut dyn Write,
    document_uris: &mut HashMap<String, String>,
    versions: &mut HashMap<String, i64>,
    published_uris: &mut HashMap<String, String>,
) -> std::io::Result<bool> {
    let prepared = copy_document_maps(request, document_uris, versions).and_then(|staged| {
        prepare_documents(
            request,
            service,
            DocumentChange::Unchanged,
            staged,
            DocumentState::new(document_uris, versions, published_uris),
        )
    });
    match prepared {
        Ok(prepared) => {
            prepared.commit(out, document_uris, versions, published_uris)?;
            Ok(true)
        }
        Err(failure) => {
            publish_notification_failure(out, request, "diagnostics were not published", failure)?;
            Ok(false)
        }
    }
}

fn diagnostic_publications<'a>(
    request: &CompilerRequest,
    view: WorkspaceView<'_>,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    diagnostics: &'a [FileDiagnostic],
) -> Result<Vec<(String, DiagnosticPublication<'a>)>, QueryError> {
    request.work(1)?;
    if !diagnostics.is_empty() {
        admit_temporary_lsp_collection(request)?;
        admit_temporary_lsp_collection(request)?;
    }
    let mut by_file: HashMap<String, (Vec<LspDiagnostic<'_>>, u64)> = HashMap::new();
    let mut by_file_capacity = 0;
    let mut positions_by_spelling: HashMap<&str, SourcePositions<'_>> = HashMap::new();
    let mut positions_capacity = 0;
    let projected: Result<(), QueryError> = (|| {
        for (index, diagnostic) in diagnostics.iter().enumerate() {
            request.work(1)?;
            let file = &diagnostic.file;
            let key = version_key_with_request(request, file)?;
            request.lookup(request_size(request, file.len())?)?;
            if !positions_by_spelling.contains_key(file.as_str()) {
                let required = request_capacity(request, positions_by_spelling.len(), 1)?;
                request.reserve_map(
                    &mut positions_by_spelling,
                    &mut positions_capacity,
                    required,
                )?;
                let positions = view.positions_with_request(request, file)?.ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("diagnostic {index} refers to unknown file `{file}`"),
                    )
                })?;
                admit_temporary_lsp_scalar(request)?;
                request.nodes(1)?;
                positions_by_spelling.insert(file, positions);
            }
            request.lookup(request_size(request, file.len())?)?;
            let positions = positions_by_spelling.get(file.as_str()).ok_or_else(|| {
                request_error(
                    request,
                    format_args!("diagnostic position index is missing"),
                )
            })?;
            let severity = match diagnostic.diagnostic.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            let (start, end) = positions.utf16_span(diagnostic.diagnostic.span)?;
            request.lookup(request_size(request, key.len())?)?;
            if !by_file.contains_key(&key) {
                let required = request_capacity(request, by_file.len(), 1)?;
                request.reserve_map(&mut by_file, &mut by_file_capacity, required)?;
                let owned_key = request.copy_temporary_text(&key)?;
                charge_owned_text_retirement_walk(request, &owned_key)?;
                admit_temporary_lsp_collection(request)?;
                admit_temporary_lsp_scalar(request)?;
                request.nodes(1)?;
                by_file.insert(owned_key, (Vec::new(), 0));
            }
            request.lookup(request_size(request, key.len())?)?;
            let (mine, capacity) = by_file.get_mut(&key).ok_or_else(|| {
                request_error(request, format_args!("diagnostic file group is missing"))
            })?;
            admit_temporary_lsp_scalar(request)?;
            request.nodes(1)?;
            request.push_vec(
                mine,
                capacity,
                LspDiagnostic {
                    code: diagnostic.diagnostic.code,
                    message: &diagnostic.diagnostic.message,
                    range: Range::from_points(start, end),
                    severity,
                    source: "wzi",
                },
            )?;
        }
        Ok(())
    })();
    if !diagnostics.is_empty() {
        retire_source_positions(request, positions_by_spelling)?;
    }
    projected?;

    // One notification per file, including the clean ones: an editor clears a
    // file's squiggles only when it is told the file has none.
    let mut files: Vec<String> = Vec::new();
    let mut files_capacity = 0;
    let mut seen = HashSet::new();
    let mut seen_capacity = 0;
    let mut file_owners_admitted = false;
    for session in view.sessions() {
        request.work(1)?;
        let session_files = session.files_with_request(request)?;
        let collected = (|| {
            for path in &session_files {
                request.work(1)?;
                let key = version_key_with_request(request, path)?;
                request.lookup(request_size(request, key.len())?)?;
                if !seen.contains(&key) {
                    if !file_owners_admitted {
                        admit_temporary_lsp_collection(request)?;
                        admit_temporary_lsp_collection(request)?;
                        file_owners_admitted = true;
                    }
                    let required = request_capacity(request, seen.len(), 1)?;
                    request.reserve_set(&mut seen, &mut seen_capacity, required)?;
                    admit_temporary_lsp_scalar(request)?;
                    request.nodes(1)?;
                    seen.insert(key);
                    let path = request.copy_temporary_text(path)?;
                    admit_temporary_lsp_scalar(request)?;
                    request.push_vec(&mut files, &mut files_capacity, path)?;
                }
            }
            Ok::<_, QueryError>(())
        })();
        session_files
            .retire_with_request(request)
            .map_err(QueryError::from)
            .and(collected)?;
    }
    if !files.is_empty() {
        admit_scalar_collection_owner(request)?;
    }
    let mut publications = Vec::new();
    let mut publications_capacity = 0;
    request.reserve_vec(&mut publications, &mut publications_capacity, files.len())?;
    for file in files {
        request.work(1)?;
        let key = version_key_with_request(request, &file)?;
        request.lookup(request_size(request, key.len())?)?;
        let mine = match by_file.remove(&key) {
            Some((mine, _)) => mine,
            None => {
                admit_scalar_collection_owner(request)?;
                Vec::new()
            }
        };
        request.lookup(request_size(request, key.len())?)?;
        let uri = match document_uris.get(&key) {
            Some(uri) => request.copy_temporary_text(uri)?,
            None => to_uri_with_request(request, &file)?,
        };
        request.lookup(request_size(request, key.len())?)?;
        let version = versions.get(&key).copied();
        admit_scalar_owner(request)?;
        request.nodes(2)?;
        request.push_vec(
            &mut publications,
            &mut publications_capacity,
            (
                key,
                DiagnosticPublication {
                    diagnostics: mine,
                    uri,
                    version,
                },
            ),
        )?;
    }
    if !by_file.is_empty() {
        charge_diagnostic_publications_retirement_walk(request, &publications)?;
        request.work(1)?;
        let unowned = by_file.keys().next().ok_or_else(|| {
            request_error(request, format_args!("diagnostic file group is missing"))
        })?;
        return Err(request_error(
            request,
            format_args!("a diagnostic refers to unknown file `{unowned}`"),
        ));
    }
    request.work(1)?;
    Ok(publications)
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
