//! `wzi lsp`: the Language Server Protocol over the same queries.
//! Positions convert between UTF-16 and bytes here, and a URI leaves with the spelling it arrived in.

mod documents;
mod features;
mod identity;
mod metering;
mod protocol;
mod transport;

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::ops::ControlFlow;
use std::sync::Arc;

use serde_json::Value;
use wizc::admission::charge_lookup;
use wizc::api::{Hover, RetireWithRequest};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::service::{QueryError, Service, prepare_json, prepare_query_error, request_error};

use crate::wire::{
    BACKLOG_EXCEEDED, INVALID_PARAMS, INVALID_REQUEST, METHOD_NOT_FOUND, NOT_INITIALIZED,
    PARSE_ERROR, REQUEST_CANCELLED,
};

use documents::{
    DocumentChange, DocumentMaps, StagedDocumentMaps, copy_document_maps, insert_uri_entry,
    insert_version_entry, prepare_documents, publish, remove_entry,
};
use features::{
    CompletionOwners, FormattedDocument, code_actions, completion_items, definition_location,
    formatted_document, formatted_edit, lsp_position, member_context, nameable_completion_owners,
    prefix_at, reference_locations, references_at, rename_at, selected_position, workspace_edit,
};
use identity::{
    document_version_with_request, document_with_request, root_path_with_request,
    version_key_with_request,
};
use protocol::{
    ClientCapabilities, CodeAction, CompletionReply, HoverReply, HoverText, MarkupContent,
    initialize_result,
};
use transport::{
    Cancellations, DisplayText, Frame, MessageParts, Notification, ShowMessage, client_response,
    message_parts, notification_method, prepare_reply, publish_failure, publish_invalid_params,
    publish_notification_failure, publish_reply, publish_request_failed, publish_temporary_reply,
    read_frames, reply, reply_error, request_method, show_error, write_prepared_message,
};

struct Server<'output> {
    output: &'output mut dyn Write,
    documents: DocumentMaps,
    service: Service,
    client_capabilities: ClientCapabilities,
    initialized: bool,
    client_initialized: bool,
    shutting_down: bool,
}

impl<'output> Server<'output> {
    fn new(output: &'output mut dyn Write) -> Self {
        Self {
            output,
            documents: DocumentMaps::default(),
            service: Service::new(),
            client_capabilities: ClientCapabilities::default(),
            initialized: false,
            client_initialized: false,
            shutting_down: false,
        }
    }

    fn lifecycle_refusal(&self, method: &str) -> Option<(i32, &'static str)> {
        if self.shutting_down && method != "exit" {
            return Some((INVALID_REQUEST, "the server is shutting down"));
        }
        if self.initialized
            && !self.client_initialized
            && !matches!(method, "initialize" | "initialized" | "shutdown" | "exit")
        {
            return Some((NOT_INITIALIZED, "the client has not sent `initialized`"));
        }
        if !self.initialized && !matches!(method, "initialize" | "exit") {
            return Some((NOT_INITIALIZED, "the server is not initialized"));
        }
        None
    }

    fn dispatch(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<ControlFlow<()>> {
        match method {
            "$/cancelRequest" => {}
            "initialize" => self.initialize(request, id, params)?,
            "initialized" => self.client_sent_initialized(request)?,
            "shutdown" => {
                self.shutting_down = true;
                reply(self.output, id, ())?;
            }
            "exit" => {
                return if self.shutting_down {
                    Ok(ControlFlow::Break(()))
                } else {
                    Err(wizexec::io::raised(
                        std::io::ErrorKind::Other,
                        "exit without shutdown",
                    ))
                };
            }
            "textDocument/didOpen" => self.did_open(request, params)?,
            "textDocument/didChange" => self.did_change(request, params)?,
            "textDocument/didSave" => self.did_save(request, params)?,
            "textDocument/didClose" => self.did_close(request, params)?,
            "textDocument/hover" => self.hover(request, id, params)?,
            "textDocument/definition" => self.definition(request, id, params)?,
            "textDocument/references" => self.references(request, id, params)?,
            "textDocument/rename" => self.rename(request, id, params)?,
            "textDocument/completion" => self.completion(request, id, params)?,
            "textDocument/codeAction" => self.code_action(request, id, params)?,
            "textDocument/formatting" => self.formatting(request, id, params)?,
            _ => {
                if let Some(id) = id {
                    reply_error(
                        self.output,
                        &id,
                        METHOD_NOT_FOUND,
                        &format!("no method `{method}`"),
                    )?;
                }
            }
        }
        Ok(ControlFlow::Continue(()))
    }

    fn initialize(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        if self.initialized {
            if let Some(id) = id {
                reply_error(
                    self.output,
                    &id,
                    INVALID_REQUEST,
                    "the server is already initialized",
                )?;
            }
            return Ok(());
        }
        let capabilities = match ClientCapabilities::from_initialize_with_request(request, params) {
            Ok(capabilities) => capabilities,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        let root = match root_path_with_request(request, params) {
            Ok(root) => root,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        let initialize_reply = initialize_result(capabilities);
        match prepare_initialize(
            request,
            &mut self.service,
            root.as_deref(),
            id.as_ref(),
            &initialize_reply,
        ) {
            Ok((response, warning)) => {
                self.client_capabilities = capabilities;
                self.initialized = true;
                if let Some(body) = response {
                    write_prepared_message(self.output, &body)?;
                }
                if let Some(body) = warning {
                    write_prepared_message(self.output, &body)?;
                }
                Ok(())
            }
            Err(error) => publish_request_failed(self.output, request, id, error),
        }
    }

    fn client_sent_initialized(&mut self, request: &CompilerRequest) -> std::io::Result<()> {
        if self.client_initialized {
            return self.notify_failure(
                request,
                "client initialization failed",
                request_error(
                    request,
                    format_args!("the client sent `initialized` more than once"),
                ),
            );
        }
        self.client_initialized = true;
        publish(request, &mut self.service, self.output, &mut self.documents)
    }

    fn did_open(&mut self, request: &CompilerRequest, params: &Value) -> std::io::Result<()> {
        const REFUSED: &str = "document was not opened";
        let (uri, path) = match document_with_request(request, params) {
            Ok(document) => document,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        let (text, version) = match opened_text_and_version(request, params) {
            Ok(opened) => opened,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        let key = match version_key_with_request(request, &path) {
            Ok(key) => key,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        if let Err(error) = refuse_reopening(request, &self.documents.versions, &key) {
            return self.notify_failure(request, REFUSED, error);
        }
        let staged = (|| {
            let mut staged = copy_document_maps(
                request,
                &self.documents.document_uris,
                &self.documents.versions,
            )?;
            insert_uri_entry(request, &mut staged, request.copy_prepaid_text(&key)?, uri)?;
            insert_version_entry(request, &mut staged, key, version)?;
            Ok::<_, QueryError>(staged)
        })();
        let change = DocumentChange::Buffer {
            file: &path,
            source: text,
        };
        self.apply_change(request, change, staged, "document open failed")
    }

    fn did_change(&mut self, request: &CompilerRequest, params: &Value) -> std::io::Result<()> {
        const REFUSED: &str = "document was not changed";
        let (path, key) = match document_key(request, params) {
            Ok(document) => document,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        let (version, text) =
            match changed_version_and_text(request, &self.documents.versions, &key, params) {
                Ok(changed) => changed,
                Err(error) => return self.notify_failure(request, REFUSED, error),
            };
        let staged = (|| {
            let mut staged = copy_document_maps(
                request,
                &self.documents.document_uris,
                &self.documents.versions,
            )?;
            insert_version_entry(request, &mut staged, key, version)?;
            Ok::<_, QueryError>(staged)
        })();
        match text {
            Some(source) => {
                let change = DocumentChange::Buffer {
                    file: &path,
                    source,
                };
                self.apply_change(request, change, staged, "document reload failed")
            }
            None => self.apply_change(
                request,
                DocumentChange::Unchanged,
                staged,
                "diagnostics were not published",
            ),
        }
    }

    fn did_save(&mut self, request: &CompilerRequest, params: &Value) -> std::io::Result<()> {
        const REFUSED: &str = "document was not saved";
        let (path, key) = match document_key(request, params) {
            Ok(document) => document,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        let change = match saved_change(request, &self.documents.versions, &key, &path, params) {
            Ok(change) => change,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        let staged = copy_document_maps(
            request,
            &self.documents.document_uris,
            &self.documents.versions,
        );
        self.apply_change(request, change, staged, "document save reload failed")
    }

    fn did_close(&mut self, request: &CompilerRequest, params: &Value) -> std::io::Result<()> {
        const REFUSED: &str = "document was not closed";
        let (path, key) = match document_key(request, params) {
            Ok(document) => document,
            Err(error) => return self.notify_failure(request, REFUSED, error),
        };
        if let Err(error) = require_closable(
            request,
            &self.documents.document_uris,
            &self.documents.versions,
            &key,
        ) {
            return self.notify_failure(request, REFUSED, error);
        }
        let staged = (|| {
            let mut staged = copy_document_maps(
                request,
                &self.documents.document_uris,
                &self.documents.versions,
            )?;
            remove_entry(
                request,
                &mut staged.document_uris,
                &mut staged.precharged_entries,
                &key,
            )?;
            remove_entry(
                request,
                &mut staged.versions,
                &mut staged.precharged_entries,
                &key,
            )?;
            Ok::<_, QueryError>(staged)
        })();
        let change = DocumentChange::Close { file: &path };
        self.apply_change(request, change, staged, "document close failed")
    }

    fn apply_change(
        &mut self,
        request: &CompilerRequest,
        change: DocumentChange<'_>,
        staged: Result<StagedDocumentMaps, QueryError>,
        failed: &str,
    ) -> std::io::Result<()> {
        let prepared = staged.and_then(|staged| {
            prepare_documents(request, &mut self.service, change, staged, &self.documents)
        });
        match prepared {
            Ok(prepared) => prepared.commit(self.output, &mut self.documents),
            Err(error) => self.notify_failure(request, failed, error),
        }
    }

    fn notify_failure(
        &mut self,
        request: &CompilerRequest,
        context: &str,
        error: QueryError,
    ) -> std::io::Result<()> {
        publish_notification_failure(self.output, request, context, error)
    }

    fn hover(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        let position = match lsp_position(request, params) {
            Ok(position) => position,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        let hover =
            selected_position(request, &self.service, &position).and_then(|(session, offset)| {
                session
                    .hover_with_request(request, &position.path, offset)
                    .map_err(QueryError::from)
            });
        match hover {
            Ok(None) => publish_reply(self.output, request, id, ()),
            Ok(Some(hover)) => {
                publish_temporary_reply(self.output, request, id, hover, |hover, id| {
                    prepare_hover_reply(request, id, hover)
                })
            }
            Err(error) => publish_invalid_params(self.output, request, id, error),
        }
    }

    fn definition(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        let position = match lsp_position(request, params) {
            Ok(position) => position,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        let definition =
            selected_position(request, &self.service, &position).and_then(|(session, offset)| {
                session
                    .definition_with_request(request, &position.path, offset)
                    .map_err(QueryError::from)
            });
        match definition {
            Ok(None) => publish_reply(self.output, request, id, ()),
            Ok(Some(location)) => {
                publish_temporary_reply(self.output, request, id, location, |location, id| {
                    let reply = definition_location(
                        request,
                        &self.service,
                        &self.documents.document_uris,
                        location,
                    )?;
                    prepare_reply(request, id, &reply)
                })
            }
            Err(error) => publish_invalid_params(self.output, request, id, error),
        }
    }

    fn rename(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        match rename_at(request, &self.service, params) {
            Ok(change) => {
                publish_temporary_reply(self.output, request, id, change, |change, id| {
                    let edit = workspace_edit(
                        request,
                        &self.service,
                        &self.documents.versions,
                        &self.documents.document_uris,
                        self.client_capabilities,
                        change,
                    )?;
                    prepare_reply(request, id, &edit)
                })
            }
            Err(error) => publish_invalid_params(self.output, request, id, error),
        }
    }

    fn references(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        match references_at(request, &self.service, params) {
            Ok(locations) => {
                publish_temporary_reply(self.output, request, id, locations, |locations, id| {
                    let replies = reference_locations(
                        request,
                        &self.service,
                        &self.documents.document_uris,
                        locations,
                    )?;
                    prepare_reply(request, id, &replies)
                })
            }
            Err(error) => publish_invalid_params(self.output, request, id, error),
        }
    }

    fn completion(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        let position = match lsp_position(request, params) {
            Ok(position) => position,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        // A member position with no legal candidates is `Some` of nothing, not a position elsewhere.
        let member_context = match member_context(request, &self.service, &position) {
            Ok(context) => context,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        let mut owners = if let Some(symbols) = member_context {
            CompletionOwners {
                symbols,
                ranked: Vec::new(),
                prefix: None,
            }
        } else {
            match nameable_completion_owners(request, &self.service, &position) {
                Ok(owners) => owners,
                Err(error) => {
                    return publish_request_failed(self.output, request, id, error);
                }
            }
        };
        let prefix = if self.client_capabilities.prefix_typability {
            prefix_at(request, &self.service, &position)
        } else {
            Ok(None)
        };
        match prefix {
            Ok(prefix) => owners.prefix = prefix,
            Err(error) => {
                let error = match owners.retire_with_request(request) {
                    Ok(()) => error,
                    Err(retirement) => QueryError::Compiler(retirement),
                };
                return publish_request_failed(self.output, request, id, error);
            }
        }
        publish_temporary_reply(self.output, request, id, owners, |owners, id| {
            let items = completion_items(
                request,
                &owners.symbols,
                &owners.ranked,
                self.client_capabilities,
            )?;
            prepare_reply(
                request,
                id,
                &CompletionReply {
                    incomplete: false,
                    items: &items,
                    prefix_typability: owners.prefix.as_ref(),
                },
            )
        })
    }

    fn code_action(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        if !self.client_capabilities.code_action_literals {
            return publish_reply(self.output, request, id, &[] as &[CodeAction]);
        }
        match code_actions(
            request,
            &self.service,
            &self.documents.document_uris,
            params,
        ) {
            Ok(actions) => publish_reply(self.output, request, id, &actions),
            Err(error) => publish_invalid_params(self.output, request, id, error),
        }
    }

    fn formatting(
        &mut self,
        request: &CompilerRequest,
        id: Option<Value>,
        params: &Value,
    ) -> std::io::Result<()> {
        let path = match document_with_request(request, params) {
            Ok((_, path)) => path,
            Err(error) => return publish_invalid_params(self.output, request, id, error),
        };
        match formatted_document(request, &self.service, &path) {
            Ok(FormattedDocument::Text(text)) => {
                publish_temporary_reply(self.output, request, id, text, |text, id| {
                    let edit = formatted_edit(request, &self.service, &path, text)?;
                    prepare_reply(request, id, &[edit])
                })
            }
            Ok(FormattedDocument::Missing) => publish_failure(
                self.output,
                request,
                id,
                "the formatted document is not open",
            ),
            Ok(FormattedDocument::Diagnostics(diagnostics)) => {
                publish_temporary_reply(self.output, request, id, diagnostics, |_, id| {
                    prepare_reply(request, id, &())
                })
            }
            Err(error) => publish_request_failed(self.output, request, id, error),
        }
    }
}

pub(crate) fn run_with_profile(
    profile: CompilerProfile,
    input: impl BufRead + Send + 'static,
    output: &mut dyn Write,
) -> std::io::Result<()> {
    let mut server = Server::new(output);
    let cancellations = Arc::new(Cancellations::default());
    let frames = read_frames(input, Arc::clone(&cancellations))?;
    loop {
        let message = match frames.recv() {
            Frame::Message(message, _) => message,
            Frame::Eof => return Ok(()),
            Frame::Malformed(why) => {
                reply_error(server.output, &Value::Null, PARSE_ERROR, &why)?;
                continue;
            }
            Frame::Unrecoverable(why) => {
                reply_error(server.output, &Value::Null, PARSE_ERROR, &why)?;
                return Err(wizexec::io::raised(std::io::ErrorKind::Other, why));
            }
            Frame::Overloaded => {
                const OVERLOADED: &str = "the LSP request backlog limit was exceeded";
                reply_error(server.output, &Value::Null, BACKLOG_EXCEEDED, OVERLOADED)?;
                return Err(wizexec::io::raised(std::io::ErrorKind::Other, OVERLOADED));
            }
            Frame::Io(error) => return Err(error),
        };
        if client_response(&message) {
            continue;
        }
        let MessageParts { id, method, params } = match message_parts(message) {
            Ok(parts) => parts,
            Err(failure) => {
                reply_error(server.output, &failure.id, failure.code, failure.message)?;
                continue;
            }
        };
        let queued = id.as_ref().map(|id| cancellations.queued(id));
        if refuse_misshapen_message(server.output, &method, id.as_ref(), &params)? {
            continue;
        }
        if let Some((code, message)) = server.lifecycle_refusal(&method) {
            if let Some(id) = &id {
                reply_error(server.output, id, code, message)?;
            }
            continue;
        }
        let request = CompilerRequest::new(profile);
        let _in_flight = match queued {
            Some(queued) => {
                let Ok(in_flight) = queued.begin(request.cancel_handle()) else {
                    reply_error(
                        server.output,
                        id.as_ref().unwrap_or(&Value::Null),
                        REQUEST_CANCELLED,
                        "the request was cancelled",
                    )?;
                    continue;
                };
                Some(in_flight)
            }
            None => None,
        };
        if server.dispatch(&request, &method, id, &params)?.is_break() {
            return Ok(());
        }
    }
}

fn prepare_initialize<T: serde::Serialize + ?Sized>(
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
                    prepare_unloaded_workspace_warning(request, error)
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

fn opened_text_and_version<'params>(
    request: &CompilerRequest,
    params: &'params Value,
) -> Result<(&'params str, i64), QueryError> {
    let Some(text) = params.pointer("/textDocument/text").and_then(Value::as_str) else {
        return Err(request_error(
            request,
            format_args!("didOpen needs textDocument.text"),
        ));
    };
    if !params
        .pointer("/textDocument/languageId")
        .is_some_and(Value::is_string)
    {
        return Err(request_error(
            request,
            format_args!("didOpen needs textDocument.languageId"),
        ));
    }
    Ok((text, document_version_with_request(request, params)?))
}

fn refuse_reopening(
    request: &CompilerRequest,
    versions: &HashMap<String, i64>,
    key: &str,
) -> Result<(), QueryError> {
    charge_lookup(request, key.len())?;
    if versions.contains_key(key) {
        return Err(request_error(request, format_args!("it is already open")));
    }
    Ok(())
}

fn document_key(request: &CompilerRequest, params: &Value) -> Result<(String, String), QueryError> {
    let (_, path) = document_with_request(request, params)?;
    let key = version_key_with_request(request, &path)?;
    Ok((path, key))
}

// Full sync: an empty list is a no-op, every event replaces the document and the last one wins.
fn changed_version_and_text<'params>(
    request: &CompilerRequest,
    versions: &HashMap<String, i64>,
    key: &str,
    params: &'params Value,
) -> Result<(i64, Option<&'params str>), QueryError> {
    let current_version = open_version(request, versions, key)?;
    let version = document_version_with_request(request, params)?;
    if version <= current_version {
        return Err(request_error(
            request,
            format_args!("version {version} does not follow {current_version}"),
        ));
    }
    let Some(changes) = params.get("contentChanges").and_then(Value::as_array) else {
        return Err(request_error(
            request,
            format_args!("didChange needs contentChanges"),
        ));
    };
    if changes.is_empty() {
        return Ok((version, None));
    }
    for change in changes {
        request.work(1)?;
        if change.get("range").is_some() || !change["text"].is_string() {
            return Err(request_error(
                request,
                format_args!("the server accepts only full-document changes"),
            ));
        }
    }
    let text = changes
        .last()
        .and_then(|change| change["text"].as_str())
        .expect("validated full-document change");
    Ok((version, Some(text)))
}

fn saved_change<'file>(
    request: &CompilerRequest,
    versions: &HashMap<String, i64>,
    key: &str,
    path: &'file str,
    params: &'file Value,
) -> Result<DocumentChange<'file>, QueryError> {
    open_version(request, versions, key)?;
    match params.get("text") {
        Some(Value::String(text)) => Ok(DocumentChange::Buffer {
            file: path,
            source: text,
        }),
        Some(_) => Err(request_error(
            request,
            format_args!("text must be a string"),
        )),
        None => Ok(DocumentChange::Unchanged),
    }
}

fn require_closable(
    request: &CompilerRequest,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    key: &str,
) -> Result<(), QueryError> {
    open_version(request, versions, key)?;
    charge_lookup(request, key.len())?;
    if !document_uris.contains_key(key) {
        return Err(request_error(
            request,
            format_args!("its open URI is missing"),
        ));
    }
    Ok(())
}

fn prepare_hover_reply(
    request: &CompilerRequest,
    id: Option<&Value>,
    hover: &Hover,
) -> Result<Option<String>, QueryError> {
    prepare_reply(
        request,
        id,
        &HoverReply {
            contents: MarkupContent {
                kind: "markdown",
                value: HoverText(hover),
            },
        },
    )
}

fn refuse_misshapen_message(
    output: &mut dyn Write,
    method: &str,
    id: Option<&Value>,
    params: &Value,
) -> std::io::Result<bool> {
    let known_notification = notification_method(method);
    let known_request = request_method(method);
    if known_notification && let Some(id) = id {
        reply_error(
            output,
            id,
            INVALID_REQUEST,
            &format!("`{method}` is a notification and must not carry an id"),
        )?;
        return Ok(true);
    }
    if known_request && id.is_none() {
        return Ok(true);
    }
    if !params.is_object() && !params.is_array() {
        if let Some(id) = id {
            reply_error(
                output,
                id,
                INVALID_PARAMS,
                "LSP method parameters must be structured",
            )?;
        } else if known_notification {
            show_error(output, "notification parameters must be structured")?;
        }
        return Ok(true);
    }
    if params.is_array() && (known_request || known_notification) {
        if let Some(id) = id {
            reply_error(
                output,
                id,
                INVALID_PARAMS,
                "standard LSP method parameters must be an object",
            )?;
        } else {
            show_error(
                output,
                "standard LSP notification parameters must be an object",
            )?;
        }
        return Ok(true);
    }
    Ok(false)
}

fn prepare_unloaded_workspace_warning(
    request: &CompilerRequest,
    error: &QueryError,
) -> Result<String, QueryError> {
    let message =
        request.format_temporary_text(format_args!("Wizzy: workspace was not loaded: {error}"))?;
    let prepared = prepare_json(
        request,
        &Notification {
            jsonrpc: "2.0",
            method: "window/showMessage",
            params: &ShowMessage {
                message: DisplayText(message.as_str()),
                kind: 1,
            },
        },
    )
    .map_err(QueryError::from);
    message
        .retire_with_request(request)
        .map_err(QueryError::from)
        .and(prepared)
}

fn open_version(
    request: &CompilerRequest,
    versions: &HashMap<String, i64>,
    key: &str,
) -> Result<i64, QueryError> {
    charge_lookup(request, key.len())?;
    versions
        .get(key)
        .copied()
        .ok_or_else(|| request_error(request, format_args!("it is not open")))
}

#[cfg(test)]
fn run(input: impl BufRead + Send + 'static, output: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, output)
}

#[cfg(test)]
mod tests;
