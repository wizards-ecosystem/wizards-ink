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

use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{BufRead, Write};
use std::sync::{Arc, Mutex, mpsc};

use serde::Serialize;
use serde_json::{Value, json};
use wizc::api::{
    At, FileDiagnostic, Fit, Hover, Location, RetireWithRequest, SourcePositions, Symbol,
    SymbolKind, WorkspaceChange,
};
use wizc::compiler_control::{CancellationHandle, CompilerError, CompilerProfile, CompilerRequest};
use wizc::diagnostics::Severity;

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};
use crate::queries::{QueryError, Service, WorkspaceView, prepare_query_error, request_error};
use crate::wire::{DetailedLine, LineEnding, MAX_MESSAGE_BYTES};

const MAX_HEADER_LINE_BYTES: usize = 8 * 1024;
const MAX_HEADER_BYTES: usize = 64 * 1024;
const LSP_COLLECTION_RETIREMENT_WALK_WORK: u64 = 1;
const LSP_SCALAR_RETIREMENT_WALK_WORK: u64 = 1;

fn contextualize_request_error(
    request: &CompilerRequest,
    error: QueryError,
    context: fmt::Arguments<'_>,
) -> QueryError {
    match error {
        QueryError::Request(message) => match message.retire_with_request(request) {
            Ok(()) => request_error(request, context),
            Err(error) => QueryError::Compiler(error),
        },
        QueryError::Compiler(error) => QueryError::Compiler(error),
    }
}

#[derive(Clone, Copy, Serialize)]
struct Position {
    character: u32,
    line: u32,
}

impl From<At> for Position {
    fn from(at: At) -> Self {
        Self {
            character: at.column,
            line: at.line,
        }
    }
}

#[derive(Clone, Copy, Serialize)]
struct Range {
    end: Position,
    start: Position,
}

impl Range {
    fn from_points(start: At, end: At) -> Self {
        Self {
            end: end.into(),
            start: start.into(),
        }
    }
}

#[derive(Serialize)]
struct TextEdit<'a> {
    #[serde(rename = "newText")]
    new_text: Cow<'a, str>,
    range: Range,
}

#[derive(Serialize)]
struct HoverReply<'a> {
    contents: MarkupContent<'a>,
}

#[derive(Serialize)]
struct MarkupContent<'a> {
    kind: &'static str,
    value: HoverText<'a>,
}

struct HoverText<'a>(&'a Hover);

impl fmt::Display for HoverText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.what)?;
        if let Some(ty) = self.0.ty.as_deref().filter(|ty| !ty.is_empty()) {
            write!(formatter, ": {ty}")?;
        }
        if let Some((first, rest)) = self.0.effects.split_first() {
            write!(formatter, "\n\nuses {first}")?;
            for effect in rest {
                write!(formatter, ", {effect}")?;
            }
        }
        if !self.0.docs.is_empty() {
            write!(formatter, "\n\n---\n\n{}", self.0.docs)?;
        }
        Ok(())
    }
}

impl Serialize for HoverText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Serialize)]
struct DefinitionReply {
    range: Range,
    uri: String,
}

#[derive(Serialize)]
struct CompletionReply<'a> {
    #[serde(rename = "isIncomplete")]
    is_incomplete: bool,
    items: &'a [CompletionItem<'a>],
}

struct CompletionOwners {
    symbols: Vec<Symbol>,
    ranked: Vec<Fit>,
}

impl RetireWithRequest for CompletionOwners {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let Self { symbols, ranked } = self;
        symbols.retire_with_request(request)?;
        ranked.retire_with_request(request)
    }
}

#[derive(Serialize)]
struct CompletionItem<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    detail: Option<&'a str>,
    kind: u32,
    label: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    preselect: Option<bool>,
    #[serde(rename = "sortText")]
    sort_text: SortText<'a>,
}

struct SortText<'a> {
    name: &'a str,
    rank: usize,
}

impl fmt::Display for SortText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:03}{}", self.rank, self.name)
    }
}

impl Serialize for SortText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Serialize)]
struct CodeActionDiagnostic {
    code: &'static str,
    message: String,
    range: Range,
}

#[derive(Serialize)]
struct CodeActionEdit {
    changes: OneFileChanges,
}

struct OneFileChanges {
    edits: Vec<TextEdit<'static>>,
    uri: String,
}

impl Serialize for OneFileChanges {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(&self.uri, &self.edits)?;
        map.end()
    }
}

#[derive(Serialize)]
struct CodeAction {
    diagnostics: [CodeActionDiagnostic; 1],
    edit: CodeActionEdit,
    kind: &'static str,
    title: String,
}

#[derive(Serialize)]
struct VersionedTextDocument {
    uri: String,
    version: Option<i64>,
}

#[derive(Serialize)]
struct TextDocumentEdit<'a> {
    edits: Vec<TextEdit<'a>>,
    #[serde(rename = "textDocument")]
    text_document: VersionedTextDocument,
}

#[derive(Serialize)]
struct RenameFile {
    kind: &'static str,
    #[serde(rename = "newUri")]
    new_uri: String,
    #[serde(rename = "oldUri")]
    old_uri: String,
}

#[derive(Serialize)]
#[serde(untagged)]
enum DocumentEdit<'a> {
    Text(TextDocumentEdit<'a>),
    Rename(RenameFile),
}

#[derive(Serialize)]
#[serde(untagged)]
enum WorkspaceEdit<'a> {
    DocumentChanges {
        #[serde(rename = "documentChanges")]
        document_changes: Vec<DocumentEdit<'a>>,
    },
    Changes {
        changes: WorkspaceChanges<'a>,
    },
}

struct WorkspaceChanges<'a> {
    entries: Vec<WorkspaceChangeEntry<'a>>,
}

struct WorkspaceChangeEntry<'a> {
    edits: Vec<TextEdit<'a>>,
    uri: String,
}

impl Serialize for WorkspaceChanges<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for entry in &self.entries {
            map.serialize_entry(&entry.uri, &entry.edits)?;
        }
        map.end()
    }
}

enum FormattedDocument {
    Text(String),
    Diagnostics(Vec<wizc::diagnostics::Diagnostic>),
    Missing,
}

#[derive(Serialize)]
struct DiagnosticPublication<'a> {
    diagnostics: Vec<LspDiagnostic<'a>>,
    uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    version: Option<i64>,
}

#[derive(Serialize)]
struct LspDiagnostic<'a> {
    code: &'a str,
    message: &'a str,
    range: Range,
    severity: u8,
    source: &'static str,
}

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

#[derive(Serialize)]
struct InitializeResult {
    capabilities: ServerCapabilities,
    #[serde(rename = "serverInfo")]
    server_info: ServerInfo,
}

#[derive(Serialize)]
struct ServerCapabilities {
    #[serde(rename = "codeActionProvider")]
    code_action_provider: CodeActionProvider,
    #[serde(rename = "completionProvider")]
    completion_provider: CompletionOptions,
    #[serde(rename = "definitionProvider")]
    definition_provider: bool,
    #[serde(rename = "documentFormattingProvider")]
    document_formatting_provider: bool,
    #[serde(rename = "hoverProvider")]
    hover_provider: bool,
    #[serde(rename = "positionEncoding")]
    position_encoding: &'static str,
    #[serde(rename = "renameProvider")]
    rename_provider: bool,
    #[serde(rename = "textDocumentSync")]
    text_document_sync: TextDocumentSync,
}

#[derive(Serialize)]
#[serde(untagged)]
enum CodeActionProvider {
    Disabled(bool),
    Options(CodeActionOptions),
}

#[derive(Serialize)]
struct CodeActionOptions {
    #[serde(rename = "codeActionKinds")]
    code_action_kinds: [&'static str; 1],
}

#[derive(Serialize)]
struct CompletionOptions {
    #[serde(rename = "triggerCharacters")]
    trigger_characters: [&'static str; 1],
}

#[derive(Serialize)]
struct TextDocumentSync {
    change: u8,
    #[serde(rename = "openClose")]
    open_close: bool,
    save: bool,
}

#[derive(Serialize)]
struct ServerInfo {
    name: &'static str,
    version: &'static str,
}

fn initialize_result(capabilities: ClientCapabilities) -> InitializeResult {
    let code_action_provider = if capabilities.code_action_literals {
        CodeActionProvider::Options(CodeActionOptions {
            code_action_kinds: ["quickfix"],
        })
    } else {
        CodeActionProvider::Disabled(false)
    };
    InitializeResult {
        capabilities: ServerCapabilities {
            code_action_provider,
            completion_provider: CompletionOptions {
                trigger_characters: ["."],
            },
            definition_provider: true,
            document_formatting_provider: true,
            hover_provider: true,
            position_encoding: "utf-16",
            rename_provider: true,
            text_document_sync: TextDocumentSync {
                change: 1,
                open_close: true,
                save: true,
            },
        },
        server_info: ServerInfo {
            name: "wzi",
            version: env!("CARGO_PKG_VERSION"),
        },
    }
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

fn definition_location(
    request: &CompilerRequest,
    service: &Service,
    document_uris: &HashMap<String, String>,
    location: &Location,
) -> Result<DefinitionReply, QueryError> {
    let session = service.for_file_with_request(request, &location.file)?;
    let positions = session
        .view()
        .positions_with_request(request, &location.file)?
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("definition refers to unknown file `{}`", location.file),
            )
        })?;
    let (start, end) = positions.utf16_span(location.span)?;
    positions.retire_with_request(request)?;
    request.nodes(1)?;
    Ok(DefinitionReply {
        range: Range::from_points(start, end),
        uri: uri_for_with_request(request, &location.file, document_uris)?,
    })
}

fn completion_items<'a>(
    request: &CompilerRequest,
    symbols: &'a [Symbol],
    ranked: &[Fit],
    capabilities: ClientCapabilities,
) -> Result<Vec<CompletionItem<'a>>, QueryError> {
    request.work(1)?;
    admit_scalar_collection_owner(request)?;
    let mut ranks = HashMap::new();
    let mut ranks_capacity = 0;
    request.reserve_map(&mut ranks, &mut ranks_capacity, ranked.len())?;
    for (rank, fit) in ranked.iter().enumerate() {
        request.work(1)?;
        let mut end = fit.text.len();
        for (index, byte) in fit.text.bytes().enumerate() {
            request.work(1)?;
            if byte == b'(' {
                end = index;
                break;
            }
        }
        let name = &fit.text[..end];
        request.lookup(request_size(request, name.len())?)?;
        if let std::collections::hash_map::Entry::Vacant(entry) = ranks.entry(name) {
            admit_scalar_owner(request)?;
            request.nodes(1)?;
            entry.insert(rank);
        }
    }
    admit_temporary_lsp_collection(request)?;
    let mut items = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut items, &mut capacity, symbols.len())?;
    for symbol in symbols {
        request.work(1)?;
        let name = symbol.name.as_str();
        let kind = completion_kind(symbol.kind, capabilities);
        request.lookup(request_size(request, name.len())?)?;
        let rank = ranks.get(name).copied();
        admit_temporary_lsp_scalar(request)?;
        request.nodes(1)?;
        request.push_vec(
            &mut items,
            &mut capacity,
            CompletionItem {
                detail: symbol.ty.as_deref(),
                kind,
                label: name,
                preselect: (rank == Some(0) && capabilities.completion_preselect).then_some(true),
                sort_text: SortText {
                    name,
                    rank: rank.unwrap_or(500),
                },
            },
        )?;
    }
    charge_lsp_collection_retirement_walk(request, ranks.len())?;
    Ok(items)
}

/// Every machine-applicable fix on a diagnostic overlapping the request's
/// range, as a workspace edit the editor can apply.
fn code_actions(
    request: &CompilerRequest,
    service: &Service,
    document_uris: &HashMap<String, String>,
    params: &Value,
) -> Result<Vec<CodeAction>, QueryError> {
    request.work(1)?;
    let (_, path) = document_with_request(request, params)?;
    let context = params
        .get("context")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            request_error(request, format_args!("code action needs a context object"))
        })?;
    if !context.get("diagnostics").is_some_and(Value::is_array) {
        return Err(request_error(
            request,
            format_args!("code action context needs a diagnostics array"),
        ));
    }
    if let Some(trigger) = context.get("triggerKind")
        && !matches!(trigger.as_u64(), Some(1 | 2))
    {
        return Err(request_error(
            request,
            format_args!("code action triggerKind must be 1 or 2"),
        ));
    }
    if let Some(only) = context.get("only") {
        let only = only.as_array().ok_or_else(|| {
            request_error(
                request,
                format_args!("code action context.only must be an array"),
            )
        })?;
        let mut accepts_quickfix = false;
        for kind in only {
            request.work(1)?;
            let Some(kind) = kind.as_str() else {
                return Err(request_error(
                    request,
                    format_args!("code action context.only must contain strings"),
                ));
            };
            request.work(request_size(request, kind.len())?)?;
            accepts_quickfix |= kind.is_empty()
                || kind == "quickfix"
                || "quickfix"
                    .strip_prefix(kind)
                    .is_some_and(|suffix| suffix.starts_with('.'));
        }
        if !accepts_quickfix {
            return Ok(Vec::new());
        }
    }
    if service
        .view()
        .session_of_with_request(request, &path)?
        .is_none()
    {
        return Ok(Vec::new());
    }
    let session = service.for_file_with_request(request, &path)?;
    let positions = session
        .view()
        .positions_with_request(request, &path)?
        .ok_or_else(|| request_error(request, format_args!("code action file is not open")))?;
    let actions = (|| {
        let start_line =
            u32_at_with_request(request, params, "/range/start/line", "range.start.line")?;
        let start_character = u32_at_with_request(
            request,
            params,
            "/range/start/character",
            "range.start.character",
        )?;
        let end_line = u32_at_with_request(request, params, "/range/end/line", "range.end.line")?;
        let end_character = u32_at_with_request(
            request,
            params,
            "/range/end/character",
            "range.end.character",
        )?;
        let start = positions
            .utf16_offset(start_line, start_character)?
            .ok_or_else(|| {
                request_error(request, format_args!("range.start is outside the document"))
            })?;
        let end = positions
            .utf16_offset(end_line, end_character)?
            .ok_or_else(|| {
                request_error(request, format_args!("range.end is outside the document"))
            })?;
        if start > end {
            return Err(request_error(
                request,
                format_args!("range start must not follow range end"),
            ));
        }

        admit_temporary_lsp_collection(request)?;
        let mut actions = Vec::new();
        let mut actions_capacity = 0;
        let diagnostics = session.diagnostics_with_request(request)?;
        let projected = (|| {
            for entry in &diagnostics {
                request.work(1)?;
                if !wizc::project::same_file_with_request(request, &entry.file, &path)?
                    || entry.diagnostic.span.end < start
                    || entry.diagnostic.span.start > end
                {
                    continue;
                }
                for fix in &entry.diagnostic.fixits {
                    request.work(1)?;
                    if fix.edits.is_empty()
                        || fix.applicability != wizc::diagnostics::Applicability::MachineApplicable
                    {
                        continue;
                    }
                    admit_temporary_lsp_collection(request)?;
                    let mut edits = Vec::new();
                    let mut edits_capacity = 0;
                    request.reserve_vec(&mut edits, &mut edits_capacity, fix.edits.len())?;
                    for edit in &fix.edits {
                        request.work(1)?;
                        let (start, end) = positions.utf16_span(edit.span)?;
                        admit_temporary_lsp_scalar(request)?;
                        request.nodes(1)?;
                        request.push_vec(
                            &mut edits,
                            &mut edits_capacity,
                            TextEdit {
                                new_text: Cow::Owned(
                                    request.copy_temporary_text(&edit.replacement)?,
                                ),
                                range: Range::from_points(start, end),
                            },
                        )?;
                    }
                    let required = request_capacity(request, actions.len(), 1)?;
                    request.reserve_vec(&mut actions, &mut actions_capacity, required)?;
                    let message = request.copy_temporary_text(&entry.diagnostic.message)?;
                    let title = request.copy_temporary_text(&fix.message)?;
                    let (diagnostic_start, diagnostic_end) =
                        positions.utf16_span(entry.diagnostic.span)?;
                    let uri = uri_for_with_request(request, &path, document_uris)?;
                    admit_temporary_lsp_scalar(request)?;
                    request.nodes(4)?;
                    request.push_vec(
                        &mut actions,
                        &mut actions_capacity,
                        CodeAction {
                            diagnostics: [CodeActionDiagnostic {
                                code: entry.diagnostic.code,
                                message,
                                range: Range::from_points(diagnostic_start, diagnostic_end),
                            }],
                            edit: CodeActionEdit {
                                changes: OneFileChanges { edits, uri },
                            },
                            kind: "quickfix",
                            title,
                        },
                    )?;
                }
            }
            Ok(actions)
        })();
        diagnostics
            .retire_with_request(request)
            .map_err(QueryError::from)
            .and(projected)
    })();
    positions.retire_with_request(request)?;
    actions
}

/// The whole document, as the range a full-file edit replaces.
fn whole_file(
    request: &CompilerRequest,
    service: &Service,
    path: &str,
) -> Result<Option<Range>, QueryError> {
    let session = service.for_file_with_request(request, path)?;
    let Some(source) = session.source_with_request(request, path)? else {
        return Ok(None);
    };
    let length = u32::try_from(source.len()).map_err(|_| {
        request_error(
            request,
            format_args!("the document is too large for an LSP range"),
        )
    })?;
    let Some(positions) = session.view().positions_with_request(request, path)? else {
        return Ok(None);
    };
    let (start, end) = positions.utf16_span(wizc::span::Span::new(0, length))?;
    positions.retire_with_request(request)?;
    request.nodes(1)?;
    Ok(Some(Range::from_points(start, end)))
}

fn formatted_edit<'a>(
    request: &CompilerRequest,
    service: &Service,
    path: &str,
    text: &'a str,
) -> Result<TextEdit<'a>, QueryError> {
    let range = whole_file(request, service, path)?.ok_or_else(|| {
        request_error(
            request,
            format_args!("the formatted document has no representable full range"),
        )
    })?;
    request.nodes(1)?;
    Ok(TextEdit {
        new_text: Cow::Borrowed(text),
        range,
    })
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
) -> Result<Vec<Fit>, QueryError> {
    let (session, offset) = selected_position(request, service, position)?;
    match session.fits_with_request(request, &position.path, offset)? {
        Some(hole) => hole
            .into_fits_with_request(request)
            .map_err(QueryError::from),
        None => Ok(Vec::new()),
    }
}

struct LspPosition {
    path: String,
    line: u32,
    character: u32,
}

fn lsp_position(request: &CompilerRequest, params: &Value) -> Result<LspPosition, QueryError> {
    let (_, path) = document_with_request(request, params)?;
    request.nodes(1)?;
    Ok(LspPosition {
        path,
        line: u32_at_with_request(request, params, "/position/line", "position.line")?,
        character: u32_at_with_request(
            request,
            params,
            "/position/character",
            "position.character",
        )?,
    })
}

fn member_context(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<Option<Vec<wizc::api::Symbol>>, QueryError> {
    let (session, offset) = selected_position(request, service, position)?;
    session
        .member_context_with_request(request, &position.path, offset)
        .map_err(QueryError::from)
}

fn selected_position<'a>(
    request: &CompilerRequest,
    service: &'a Service,
    position: &LspPosition,
) -> Result<(&'a wizc::api::Session, u32), QueryError> {
    let session = service.for_file_with_request(request, &position.path)?;
    let positions = session
        .view()
        .positions_with_request(request, &position.path)?
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("position refers to a file outside the selected session"),
            )
        })?;
    let offset = positions.utf16_offset(position.line, position.character)?;
    positions.retire_with_request(request)?;
    let offset = offset.ok_or_else(|| {
        request_error(
            request,
            format_args!("position does not fall on a UTF-16 boundary in the document"),
        )
    })?;
    Ok((session, offset))
}

fn rename_at(
    request: &CompilerRequest,
    service: &Service,
    params: &Value,
) -> Result<WorkspaceChange, QueryError> {
    request.work(1)?;
    let position = lsp_position(request, params)?;
    let new_name = params
        .get("newName")
        .and_then(Value::as_str)
        .ok_or_else(|| request_error(request, format_args!("rename needs `newName`")))?;
    let (session, offset) = selected_position(request, service, &position)?;
    session
        .rename_with_request(request, &position.path, offset, new_name)
        .map_err(|failure| crate::queries::rename_query_error(request, failure))
}

fn workspace_edit<'a>(
    request: &CompilerRequest,
    service: &Service,
    versions: &HashMap<String, i64>,
    document_uris: &HashMap<String, String>,
    capabilities: ClientCapabilities,
    change: &'a WorkspaceChange,
) -> Result<WorkspaceEdit<'a>, QueryError> {
    request.work(1)?;
    if !change.renames.is_empty() && !capabilities.rename_files {
        return Err(request_error(
            request,
            format_args!("the client does not support file-renaming workspace edits"),
        ));
    }
    let has_output_entries = if capabilities.document_changes {
        !change.edits.is_empty() || !change.renames.is_empty()
    } else {
        !change.edits.is_empty()
    };
    if has_output_entries {
        admit_temporary_lsp_collection(request)?;
    }
    let mut document_changes = Vec::new();
    let mut document_changes_capacity = 0;
    let mut changes = WorkspaceChanges {
        entries: Vec::new(),
    };
    let mut changes_capacity = 0;
    let mut changes_key_bytes = 0;
    if !change.edits.is_empty() {
        admit_temporary_lsp_collection(request)?;
    }
    let mut seen_edit_files = HashSet::new();
    let mut seen_edit_files_capacity = 0;
    for file_edits in &change.edits {
        request.work(1)?;
        let file = file_edits.file.as_str();
        let key = version_key_with_request(request, file)?;
        request.lookup(request_size(request, key.len())?)?;
        if seen_edit_files.contains(&key) {
            return Err(request_error(
                request,
                format_args!("rename query returned more than one edit group for `{file}`"),
            ));
        }
        let required = request_capacity(request, seen_edit_files.len(), 1)?;
        request.reserve_set(
            &mut seen_edit_files,
            &mut seen_edit_files_capacity,
            required,
        )?;
        admit_temporary_lsp_scalar(request)?;
        request.nodes(1)?;
        let revision = file_edits.revision;
        let session = service
            .for_file_with_request(request, file)
            .map_err(|error| {
                contextualize_request_error(
                    request,
                    error,
                    format_args!("rename edit group refers to unknown file `{file}`"),
                )
            })?;
        let current_revision = session
            .revision_with_request(request, file)?
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("rename edit group refers to unknown file `{file}`"),
                )
            })?;
        if revision != current_revision {
            return Err(request_error(
                request,
                format_args!(
                    "rename edit group for `{file}` has stale revision {revision}; current revision is {current_revision}"
                ),
            ));
        }
        let positions = session
            .view()
            .positions_with_request(request, file)?
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("rename edit group refers to unknown file `{file}`"),
                )
            })?;
        let edits = (|| {
            let source_length = session
                .source_with_request(request, file)?
                .ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("rename edit group refers to unknown file `{file}`"),
                    )
                })?
                .len();
            if !file_edits.edits.is_empty() {
                admit_temporary_lsp_collection(request)?;
                admit_temporary_lsp_collection(request)?;
            }
            let mut edits = Vec::new();
            let mut edits_capacity = 0;
            request.reserve_vec(&mut edits, &mut edits_capacity, file_edits.edits.len())?;
            let mut spans = Vec::new();
            let mut spans_capacity = 0;
            request.reserve_vec(&mut spans, &mut spans_capacity, file_edits.edits.len())?;
            for (edit_index, edit) in file_edits.edits.iter().enumerate() {
                request.work(1)?;
                let span = edit.span;
                if span.end < span.start {
                    return Err(request_error(
                        request,
                        format_args!(
                            "rename edit {edit_index} for `{file}` has a reversed byte span"
                        ),
                    ));
                }
                if span.start as usize > source_length {
                    return Err(request_error(
                        request,
                        format_args!(
                            "rename edit {edit_index} for `{file}` starts outside the source"
                        ),
                    ));
                }
                if span.end as usize > source_length {
                    return Err(request_error(
                        request,
                        format_args!(
                            "rename edit {edit_index} for `{file}` ends outside the source"
                        ),
                    ));
                }
                admit_temporary_lsp_scalar(request)?;
                request.push_vec(&mut spans, &mut spans_capacity, span)?;
                let (start, end) = positions.utf16_span(span)?;
                admit_temporary_lsp_scalar(request)?;
                request.nodes(1)?;
                request.push_vec(
                    &mut edits,
                    &mut edits_capacity,
                    TextEdit {
                        new_text: Cow::Borrowed(&edit.replacement),
                        range: Range::from_points(start, end),
                    },
                )?;
            }
            let span_count = request_size(request, spans.len())?;
            let span_key_bytes = request_work_product(request, span_count, 8)?;
            request.sort(span_count, span_key_bytes)?;
            spans.sort_by_key(|span| (span.start, span.end));
            for pair in spans.windows(2) {
                request.work(1)?;
                let previous = pair[0];
                let span = pair[1];
                let overlap = span.start < previous.end && previous.start < span.end
                    || span.start == span.end
                        && previous.start == previous.end
                        && span.start == previous.start;
                if overlap {
                    return Err(request_error(
                        request,
                        format_args!(
                            "rename edits for `{file}` overlap at byte span {}..{}",
                            span.start, span.end
                        ),
                    ));
                }
            }
            Ok(edits)
        })();
        positions.retire_with_request(request)?;
        let edits = edits?;
        request.lookup(request_size(request, key.len())?)?;
        let version = versions.get(&key).copied();
        let uri = uri_for_with_request(request, file, document_uris)?;
        charge_owned_text_retirement_walk(request, &uri)?;
        seen_edit_files.insert(key);
        if capabilities.document_changes {
            admit_temporary_lsp_scalar(request)?;
            request.nodes(3)?;
            request.push_vec(
                &mut document_changes,
                &mut document_changes_capacity,
                DocumentEdit::Text(TextDocumentEdit {
                    edits,
                    text_document: VersionedTextDocument { uri, version },
                }),
            )?;
        } else {
            request.lookup(request_size(request, uri.len())?)?;
            request.nodes(1)?;
            changes_key_bytes = request_work_sum(
                request,
                changes_key_bytes,
                request_size(request, uri.len())?,
            )?;
            admit_temporary_lsp_scalar(request)?;
            request.push_vec(
                &mut changes.entries,
                &mut changes_capacity,
                WorkspaceChangeEntry { edits, uri },
            )?;
        }
    }
    if !change.renames.is_empty() {
        admit_temporary_lsp_collection(request)?;
    }
    let mut seen_renames = HashSet::new();
    let mut seen_renames_capacity = 0;
    for rename in &change.renames {
        request.work(1)?;
        let old_file = rename.old_file.as_str();
        let new_file = rename.new_file.as_str();
        let key = version_key_with_request(request, old_file)?;
        request.lookup(request_size(request, key.len())?)?;
        if seen_renames.contains(&key) {
            return Err(request_error(
                request,
                format_args!("rename query returned more than one file operation for `{old_file}`"),
            ));
        }
        let required = request_capacity(request, seen_renames.len(), 1)?;
        request.reserve_set(&mut seen_renames, &mut seen_renames_capacity, required)?;
        admit_temporary_lsp_scalar(request)?;
        request.nodes(1)?;
        seen_renames.insert(key);
        let revision = rename.revision;
        let session = service
            .for_file_with_request(request, old_file)
            .map_err(|error| {
                contextualize_request_error(
                    request,
                    error,
                    format_args!("file rename refers to unknown file `{old_file}`"),
                )
            })?;
        let current_revision = session
            .revision_with_request(request, old_file)?
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("file rename refers to unknown file `{old_file}`"),
                )
            })?;
        if revision != current_revision {
            return Err(request_error(
                request,
                format_args!(
                    "file rename for `{old_file}` has stale revision {revision}; current revision is {current_revision}"
                ),
            ));
        }
        let new_uri = to_uri_with_request(request, new_file)?;
        charge_owned_text_retirement_walk(request, &new_uri)?;
        let old_uri = uri_for_with_request(request, old_file, document_uris)?;
        charge_owned_text_retirement_walk(request, &old_uri)?;
        admit_temporary_lsp_scalar(request)?;
        request.nodes(2)?;
        request.push_vec(
            &mut document_changes,
            &mut document_changes_capacity,
            DocumentEdit::Rename(RenameFile {
                kind: "rename",
                new_uri,
                old_uri,
            }),
        )?;
    }
    request.nodes(1)?;
    if capabilities.document_changes {
        Ok(WorkspaceEdit::DocumentChanges { document_changes })
    } else {
        request.sort(
            request_size(request, changes.entries.len())?,
            changes_key_bytes,
        )?;
        changes
            .entries
            .sort_unstable_by(|left, right| left.uri.cmp(&right.uri));
        Ok(WorkspaceEdit::Changes { changes })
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

fn retire_source_positions(
    request: &CompilerRequest,
    positions: HashMap<&str, SourcePositions<'_>>,
) -> Result<(), CompilerError> {
    charge_lsp_collection_retirement_walk(request, positions.len())?;
    for positions in positions.into_values() {
        positions.retire_with_request(request)?;
    }
    Ok(())
}

fn completion_kind(kind: SymbolKind, capabilities: ClientCapabilities) -> u32 {
    let (exact, fallback) = match kind {
        SymbolKind::Function | SymbolKind::Builtin => (3, 3),
        SymbolKind::Constant => (21, 12),
        SymbolKind::Struct => (22, 7),
        SymbolKind::Enum => (13, 13),
        SymbolKind::Variant => (20, 13),
        SymbolKind::Module => (9, 9),
        SymbolKind::Binding | SymbolKind::Parameter => (6, 6),
    };
    if capabilities.supports_completion_kind(exact) {
        exact
    } else {
        fallback
    }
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

fn request_size(request: &CompilerRequest, value: usize) -> Result<u64, CompilerError> {
    u64::try_from(value).map_err(|_| request.fail(CompilerError::AllocationFailed))
}

fn request_capacity(
    request: &CompilerRequest,
    current: usize,
    additional: usize,
) -> Result<usize, CompilerError> {
    current
        .checked_add(additional)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn request_work_sum(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn request_work_product(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_mul(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn admit_temporary_lsp_collection(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_scalar_collection_owner(request)?;
    request.work(LSP_COLLECTION_RETIREMENT_WALK_WORK)
}

fn admit_temporary_lsp_scalar(request: &CompilerRequest) -> Result<(), CompilerError> {
    admit_scalar_owner(request)?;
    request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)
}

fn charge_lsp_collection_retirement_walk(
    request: &CompilerRequest,
    element_count: usize,
) -> Result<(), CompilerError> {
    request.work(LSP_COLLECTION_RETIREMENT_WALK_WORK)?;
    for _ in 0..element_count {
        request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)?;
    }
    Ok(())
}

fn charge_owned_text_retirement_walk(
    request: &CompilerRequest,
    text: &str,
) -> Result<(), CompilerError> {
    if text.is_empty() {
        Ok(())
    } else {
        request.work(LSP_SCALAR_RETIREMENT_WALK_WORK)
    }
}

fn json_field_with_request<'a>(
    request: &CompilerRequest,
    value: &'a Value,
    name: &str,
) -> Result<Option<&'a Value>, CompilerError> {
    request.work(1)?;
    request.lookup(request_size(request, name.len())?)?;
    Ok(value.as_object().and_then(|object| object.get(name)))
}

fn json_path_with_request<'a>(
    request: &CompilerRequest,
    value: &'a Value,
    path: &[&str],
) -> Result<Option<&'a Value>, CompilerError> {
    let mut value = Some(value);
    for name in path {
        let Some(current) = value else {
            return Ok(None);
        };
        value = json_field_with_request(request, current, name)?;
    }
    request.poll()?;
    Ok(value)
}

impl ClientCapabilities {
    #[cfg(test)]
    fn from_initialize(params: &Value) -> Result<ClientCapabilities, QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let capabilities = Self::from_initialize_with_request(&request, params);
        request.try_publish()?;
        capabilities
    }

    fn from_initialize_with_request(
        request: &CompilerRequest,
        params: &Value,
    ) -> Result<ClientCapabilities, QueryError> {
        request.work(1)?;
        if let Some(capabilities) = json_field_with_request(request, params, "capabilities")?
            && !capabilities.is_object()
        {
            return Err(request_error(
                request,
                format_args!("capabilities must be an object"),
            ));
        }
        if let Some(encodings) = json_path_with_request(
            request,
            params,
            &["capabilities", "general", "positionEncodings"],
        )? {
            let encodings = encodings.as_array().ok_or_else(|| {
                request_error(
                    request,
                    format_args!("general.positionEncodings must be an array"),
                )
            })?;
            let mut utf16 = false;
            for encoding in encodings {
                request.work(1)?;
                let encoding = encoding.as_str().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("general.positionEncodings must contain strings"),
                    )
                })?;
                request.lookup(request_size(request, encoding.len())?)?;
                utf16 |= encoding == "utf-16";
            }
            if !utf16 {
                return Err(request_error(
                    request,
                    format_args!("the client must support UTF-16 positions"),
                ));
            }
        }
        let document_changes = match json_path_with_request(
            request,
            params,
            &[
                "capabilities",
                "workspace",
                "workspaceEdit",
                "documentChanges",
            ],
        )? {
            Some(value) => value.as_bool().ok_or_else(|| {
                request_error(
                    request,
                    format_args!("workspaceEdit.documentChanges must be boolean"),
                )
            })?,
            None => false,
        };
        let rename_files = match json_path_with_request(
            request,
            params,
            &[
                "capabilities",
                "workspace",
                "workspaceEdit",
                "resourceOperations",
            ],
        )? {
            Some(value) => {
                let operations = value.as_array().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("workspaceEdit.resourceOperations must be an array"),
                    )
                })?;
                let mut rename = false;
                for operation in operations {
                    request.work(1)?;
                    let operation = operation.as_str().ok_or_else(|| {
                        request_error(
                            request,
                            format_args!("workspaceEdit.resourceOperations must contain strings"),
                        )
                    })?;
                    request.lookup(request_size(request, operation.len())?)?;
                    rename |= operation == "rename";
                }
                rename
            }
            None => false,
        };
        let code_action_literals = match json_path_with_request(
            request,
            params,
            &["capabilities", "textDocument", "codeAction"],
        )? {
            Some(value) => {
                let code_action = value.as_object().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("textDocument.codeAction must be an object"),
                    )
                })?;
                request.lookup(request_size(request, "codeActionLiteralSupport".len())?)?;
                match code_action.get("codeActionLiteralSupport") {
                    Some(value) => {
                        let support = value.as_object().ok_or_else(|| {
                            request_error(
                                request,
                                format_args!("codeActionLiteralSupport must be an object"),
                            )
                        })?;
                        request.work(1)?;
                        request.lookup(request_size(request, "codeActionKind".len())?)?;
                        let kind = support
                            .get("codeActionKind")
                            .and_then(Value::as_object)
                            .ok_or_else(|| {
                                request_error(
                                    request,
                                    format_args!(
                                        "codeActionLiteralSupport.codeActionKind.valueSet must be an array"
                                    ),
                                )
                            })?;
                        request.lookup(request_size(request, "valueSet".len())?)?;
                        let kinds = kind.get("valueSet").and_then(Value::as_array)
                            .ok_or_else(|| {
                                request_error(
                                    request,
                                    format_args!(
                                        "codeActionLiteralSupport.codeActionKind.valueSet must be an array"
                                    ),
                                )
                            })?;
                        for kind in kinds {
                            request.work(1)?;
                            if !kind.is_string() {
                                return Err(request_error(
                                    request,
                                    format_args!(
                                        "codeActionLiteralSupport.codeActionKind.valueSet must contain strings"
                                    ),
                                ));
                            }
                        }
                        true
                    }
                    None => false,
                }
            }
            None => false,
        };
        let completion_preselect = match json_path_with_request(
            request,
            params,
            &[
                "capabilities",
                "textDocument",
                "completion",
                "completionItem",
                "preselectSupport",
            ],
        )? {
            Some(value) => value.as_bool().ok_or_else(|| {
                request_error(
                    request,
                    format_args!("completionItem.preselectSupport must be boolean"),
                )
            })?,
            None => false,
        };
        let completion_kind_mask = match json_path_with_request(
            request,
            params,
            &[
                "capabilities",
                "textDocument",
                "completion",
                "completionItemKind",
                "valueSet",
            ],
        )? {
            Some(value) => {
                let kinds = value.as_array().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("completionItemKind.valueSet must be an array"),
                    )
                })?;
                let mut mask = 0_u32;
                for kind in kinds {
                    request.work(1)?;
                    let kind = kind
                        .as_u64()
                        .filter(|kind| *kind <= i32::MAX as u64)
                        .ok_or_else(|| {
                            request_error(
                                request,
                                format_args!(
                                    "completionItemKind.valueSet must contain LSP unsigned integers"
                                ),
                            )
                        })?;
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

fn document_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<(String, String), QueryError> {
    request.work(1)?;
    let uri = params
        .pointer("/textDocument/uri")
        .and_then(Value::as_str)
        .ok_or_else(|| request_error(request, format_args!("request needs textDocument.uri")))?;
    let uri = request.copy_temporary_text(uri)?;
    charge_owned_text_retirement_walk(request, &uri)?;
    let path = from_uri_with_request(request, &uri)?;
    charge_owned_text_retirement_walk(request, &path)?;
    request.nodes(1)?;
    Ok((uri, path))
}

fn document_version_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<i64, QueryError> {
    request.work(1)?;
    let version = params
        .pointer("/textDocument/version")
        .and_then(Value::as_i64)
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("textDocument.version must be a signed 32-bit integer"),
            )
        })?;
    i32::try_from(version).map(i64::from).map_err(|_| {
        request_error(
            request,
            format_args!("textDocument.version must be a signed 32-bit integer"),
        )
    })
}

#[cfg(test)]
fn version_key(path: &str) -> String {
    wizc::project::file_key(path)
}

fn version_key_with_request(request: &CompilerRequest, path: &str) -> Result<String, QueryError> {
    admit_scalar_owner(request)?;
    let key = wizc::project::file_key_with_request(request, path)?;
    charge_owned_text_retirement_walk(request, &key)?;
    Ok(key)
}

fn u32_at_with_request(
    request: &CompilerRequest,
    params: &Value,
    pointer: &str,
    name: &str,
) -> Result<u32, QueryError> {
    request.work(request_work_sum(
        request,
        request_size(request, pointer.len())?,
        1,
    )?)?;
    let value = params
        .pointer(pointer)
        .ok_or_else(|| request_error(request, format_args!("request needs {name}")))?;
    let number = value.as_u64().ok_or_else(|| {
        request_error(request, format_args!("{name} must be an unsigned integer"))
    })?;
    u32::try_from(number).map_err(|_| request_error(request, format_args!("{name} is too large")))
}

fn uri_for_with_request(
    request: &CompilerRequest,
    path: &str,
    document_uris: &HashMap<String, String>,
) -> Result<String, QueryError> {
    let key = version_key_with_request(request, path)?;
    request.lookup(request_size(request, key.len())?)?;
    match document_uris.get(&key) {
        Some(uri) => request.copy_temporary_text(uri).map_err(QueryError::from),
        None => to_uri_with_request(request, path),
    }
}

#[cfg(test)]
fn root_path(params: &Value) -> Result<Option<String>, QueryError> {
    let request = CompilerRequest::new(CompilerProfile::default());
    let root = root_path_with_request(&request, params);
    request.try_publish()?;
    root
}

fn root_path_with_request(
    request: &CompilerRequest,
    params: &Value,
) -> Result<Option<String>, QueryError> {
    request.work(1)?;
    if let Some(value) = json_field_with_request(request, params, "rootUri")?
        && !value.is_null()
    {
        let uri = value
            .as_str()
            .ok_or_else(|| request_error(request, format_args!("rootUri must be a URI or null")))?;
        return from_uri_with_request(request, uri).map(Some);
    }
    if let Some(folders) = json_field_with_request(request, params, "workspaceFolders")?
        && let Some(first) = folders.as_array().and_then(|folders| folders.first())
        && let Some(value) = json_field_with_request(request, first, "uri")?
    {
        let uri = value.as_str().ok_or_else(|| {
            request_error(
                request,
                format_args!("workspace folder URI must be a string"),
            )
        })?;
        return from_uri_with_request(request, uri).map(Some);
    }
    match json_field_with_request(request, params, "rootPath")? {
        Some(value) if !value.is_null() => {
            let path = value.as_str().ok_or_else(|| {
                request_error(request, format_args!("rootPath must be a path or null"))
            })?;
            Ok(Some(request.copy_temporary_text(path)?))
        }
        _ => Ok(None),
    }
}

/// `file:///C:/a/b.wzi` is a Windows path; `file:///home/u/b.wzi` is not.
#[cfg(test)]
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

fn from_uri_with_request(request: &CompilerRequest, uri: &str) -> Result<String, QueryError> {
    request.work(1)?;
    if wizc::project::is_virtual_uri_with_request(request, uri)? {
        return request.copy_temporary_text(uri).map_err(QueryError::from);
    }
    let (scheme, hierarchy) = uri
        .split_once(':')
        .ok_or_else(|| request_error(request, format_args!("document URI needs a scheme")))?;
    request.work(request_work_sum(
        request,
        request_size(request, scheme.len())?,
        request_size(request, hierarchy.len())?,
    )?)?;
    if !scheme.eq_ignore_ascii_case("file") {
        return Err(request_error(
            request,
            format_args!("document URI has an invalid scheme"),
        ));
    }
    if hierarchy.contains(['?', '#']) {
        return Err(request_error(
            request,
            format_args!("file URI must not have a query or fragment"),
        ));
    }
    if hierarchy.contains('\\') {
        return Err(request_error(
            request,
            format_args!("file URI path must use forward slashes"),
        ));
    }

    let (decoded, decoded_retirement_admitted) =
        if let Some(authority_and_path) = hierarchy.strip_prefix("//") {
            request.work(1)?;
            let Some(slash) = authority_and_path.find('/') else {
                return Err(request_error(
                    request,
                    format_args!("file URI needs an absolute path"),
                ));
            };
            request.work(request_size(request, request_capacity(request, slash, 1)?)?)?;
            let authority = percent_decode_with_request(request, &authority_and_path[..slash])?;
            charge_owned_text_retirement_walk(request, &authority)?;
            let path = percent_decode_path_with_request(request, &authority_and_path[slash..])?;
            charge_owned_text_retirement_walk(request, &path)?;
            if authority.is_empty() || authority.eq_ignore_ascii_case("localhost") {
                (path, true)
            } else {
                for character in authority.chars() {
                    request.work(1)?;
                    if character.is_control()
                        || character.is_whitespace()
                        || matches!(character, '/' | '\\' | '@' | '?' | '#')
                    {
                        return Err(request_error(
                            request,
                            format_args!("file URI has an invalid authority"),
                        ));
                    }
                }
                if !cfg!(windows) {
                    return Err(request_error(
                        request,
                        format_args!("non-local file URI cannot be mapped on this platform"),
                    ));
                }
                (
                    request.format_temporary_text(format_args!("//{authority}{path}"))?,
                    false,
                )
            }
        } else if hierarchy.starts_with('/') {
            (percent_decode_path_with_request(request, hierarchy)?, false)
        } else {
            return Err(request_error(
                request,
                format_args!("file URI needs an absolute path"),
            ));
        };
    if !decoded_retirement_admitted {
        charge_owned_text_retirement_walk(request, &decoded)?;
    }
    for byte in decoded.bytes() {
        request.work(1)?;
        if byte == 0 {
            return Err(request_error(
                request,
                format_args!("file URI path contains a null byte"),
            ));
        }
    }
    if let Some(rest) = decoded.strip_prefix('/')
        && cfg!(windows)
        && rest.len() > 1
        && rest.as_bytes()[0].is_ascii_alphabetic()
        && rest.as_bytes()[1] == b':'
    {
        request.copy_temporary_text(rest).map_err(QueryError::from)
    } else {
        Ok(decoded)
    }
}

#[cfg(test)]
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

fn to_uri_with_request(request: &CompilerRequest, path: &str) -> Result<String, QueryError> {
    request.work(1)?;
    if path
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("file://"))
        || wizc::project::is_virtual_uri_with_request(request, path)?
    {
        return request.copy_temporary_text(path).map_err(QueryError::from);
    }
    let normalized = if cfg!(windows) {
        admit_scalar_collection_owner(request)?;
        let mut bytes = Vec::new();
        let mut capacity = 0;
        request.reserve_vec(&mut bytes, &mut capacity, path.len())?;
        for byte in path.bytes() {
            request.work(1)?;
            admit_scalar_owner(request)?;
            request.push_vec(
                &mut bytes,
                &mut capacity,
                if byte == b'\\' { b'/' } else { byte },
            )?;
        }
        String::from_utf8(bytes).map_err(|_| {
            request_error(
                request,
                format_args!("document path contains invalid UTF-8"),
            )
        })?
    } else {
        request.copy_temporary_text(path)?
    };
    charge_owned_text_retirement_walk(request, &normalized)?;
    let slashed = percent_encode_with_request(request, &normalized)?;
    charge_owned_text_retirement_walk(request, &slashed)?;
    if cfg!(windows)
        && let Some(unc) = slashed.strip_prefix("//")
    {
        return request
            .format_temporary_text(format_args!("file://{unc}"))
            .map_err(QueryError::from);
    }
    if slashed.starts_with('/') {
        request
            .format_temporary_text(format_args!("file://{slashed}"))
            .map_err(QueryError::from)
    } else {
        request
            .format_temporary_text(format_args!("file:///{slashed}"))
            .map_err(QueryError::from)
    }
}

#[cfg(test)]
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

fn percent_decode_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<String, QueryError> {
    let bytes = text.as_bytes();
    admit_scalar_collection_owner(request)?;
    let mut out = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut out, &mut capacity, bytes.len())?;
    let mut index = 0;
    while index < bytes.len() {
        request.work(1)?;
        let byte = if bytes[index] == b'%' {
            let Some(high) = bytes.get(index + 1).copied() else {
                charge_lsp_collection_retirement_walk(request, out.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an incomplete percent escape"),
                ));
            };
            let Some(low) = bytes.get(index + 2).copied() else {
                charge_lsp_collection_retirement_walk(request, out.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an incomplete percent escape"),
                ));
            };
            let Some(high) = hex_digit(high) else {
                charge_lsp_collection_retirement_walk(request, out.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an invalid percent escape"),
                ));
            };
            let Some(low) = hex_digit(low) else {
                charge_lsp_collection_retirement_walk(request, out.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an invalid percent escape"),
                ));
            };
            index += 3;
            high * 16 + low
        } else {
            let byte = bytes[index];
            index += 1;
            byte
        };
        admit_scalar_owner(request)?;
        request.push_vec(&mut out, &mut capacity, byte)?;
    }
    match String::from_utf8(out) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.into_bytes();
            charge_lsp_collection_retirement_walk(request, bytes.len())?;
            Err(request_error(
                request,
                format_args!("file URI contains invalid UTF-8"),
            ))
        }
    }
}

fn hex_digit(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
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

fn percent_decode_path_with_request(
    request: &CompilerRequest,
    path: &str,
) -> Result<String, QueryError> {
    admit_scalar_collection_owner(request)?;
    let mut bytes = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut bytes, &mut capacity, path.len())?;
    for (index, segment) in path.split('/').enumerate() {
        request.work(1)?;
        if index > 0 {
            admit_scalar_owner(request)?;
            request.push_vec(&mut bytes, &mut capacity, b'/')?;
        }
        let segment = match percent_decode_with_request(request, segment) {
            Ok(segment) => segment,
            Err(error) => {
                if request.poll().is_ok() {
                    charge_lsp_collection_retirement_walk(request, bytes.len())?;
                }
                return Err(error);
            }
        };
        charge_owned_text_retirement_walk(request, &segment)?;
        for byte in segment.bytes() {
            request.work(1)?;
            if byte == b'/' || cfg!(windows) && byte == b'\\' {
                charge_lsp_collection_retirement_walk(request, bytes.len())?;
                return Err(request_error(
                    request,
                    format_args!("file URI has an encoded path separator"),
                ));
            }
            admit_scalar_owner(request)?;
            request.push_vec(&mut bytes, &mut capacity, byte)?;
        }
    }
    match String::from_utf8(bytes) {
        Ok(text) => Ok(text),
        Err(error) => {
            let bytes = error.into_bytes();
            charge_lsp_collection_retirement_walk(request, bytes.len())?;
            Err(request_error(
                request,
                format_args!("file URI contains invalid UTF-8"),
            ))
        }
    }
}

#[cfg(test)]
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

fn percent_encode_with_request(
    request: &CompilerRequest,
    text: &str,
) -> Result<String, QueryError> {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    admit_scalar_collection_owner(request)?;
    let mut out = Vec::new();
    let mut capacity = 0;
    request.reserve_vec(&mut out, &mut capacity, text.len())?;
    for byte in text.bytes() {
        request.work(1)?;
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' | b'/' | b':' => {
                admit_scalar_owner(request)?;
                request.push_vec(&mut out, &mut capacity, byte)?;
            }
            _ => {
                admit_scalar_owner(request)?;
                request.push_vec(&mut out, &mut capacity, b'%')?;
                admit_scalar_owner(request)?;
                request.push_vec(&mut out, &mut capacity, HEX[(byte >> 4) as usize])?;
                admit_scalar_owner(request)?;
                request.push_vec(&mut out, &mut capacity, HEX[(byte & 0x0f) as usize])?;
            }
        }
    }
    String::from_utf8(out).map_err(|_| {
        request_error(
            request,
            format_args!("document path contains invalid UTF-8"),
        )
    })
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

fn prepare_reply<T: Serialize + ?Sized>(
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

#[derive(Serialize)]
struct Reply<'a, T: ?Sized> {
    id: &'a Value,
    jsonrpc: &'static str,
    result: &'a T,
}

#[derive(Serialize)]
struct Notification<'a, T: ?Sized> {
    jsonrpc: &'static str,
    method: &'a str,
    params: &'a T,
}

#[derive(Serialize)]
struct EmptyDiagnostics<'a> {
    diagnostics: &'a [()],
    uri: &'a str,
}

#[derive(Serialize)]
struct ShowMessage<'a> {
    message: &'a str,
    #[serde(rename = "type")]
    kind: u8,
}

#[derive(Serialize)]
#[serde(bound(serialize = "E: std::fmt::Display"))]
struct DisplayShowMessage<'a, E: std::fmt::Display + ?Sized> {
    message: DisplayText<'a, E>,
    #[serde(rename = "type")]
    kind: u8,
}

struct ContextualQueryFailure<'a> {
    context: &'a str,
    failure: &'a QueryError,
}

impl std::fmt::Display for ContextualQueryFailure<'_> {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(formatter, "Wizzy: {}: {}", self.context, self.failure)
    }
}

fn prepare_json<T: Serialize + ?Sized>(
    request: &CompilerRequest,
    value: &T,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_json(value)?;
    answer.finish()
}

fn publish_reply<T: Serialize>(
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

fn publish_temporary_reply<T: RetireWithRequest>(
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

fn write_prepared_message(out: &mut dyn Write, body: &str) -> std::io::Result<()> {
    write!(out, "Content-Length: {}\r\n\r\n", body.len())?;
    out.write_all(body.as_bytes())?;
    out.flush()
}

fn write_message<T: Serialize + ?Sized>(out: &mut dyn Write, payload: &T) -> std::io::Result<()> {
    let body = serde_json::to_string(payload).map_err(std::io::Error::other)?;
    write_prepared_message(out, &body)
}

fn reply<T: Serialize>(out: &mut dyn Write, id: Option<Value>, result: T) -> std::io::Result<()> {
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

fn error(out: &mut dyn Write, id: Value, code: i32, message: &str) -> std::io::Result<()> {
    write_message(
        out,
        &PlainErrorReply {
            error: PlainError { code, message },
            id: &id,
            jsonrpc: "2.0",
        },
    )
}

#[derive(Serialize)]
struct PlainErrorReply<'a> {
    error: PlainError<'a>,
    id: &'a Value,
    jsonrpc: &'static str,
}

#[derive(Serialize)]
struct PlainError<'a> {
    code: i32,
    message: &'a str,
}

fn request_failed<E: LspFailure + ?Sized>(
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

#[derive(Serialize)]
struct ErrorReply<'a, E: std::fmt::Display + ?Sized> {
    error: PublishedError<'a, E>,
    id: &'a Value,
    jsonrpc: &'static str,
}

#[derive(Serialize)]
struct PublishedError<'a, E: std::fmt::Display + ?Sized> {
    code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    data: Option<&'a E>,
    message: DisplayText<'a, E>,
}

struct DisplayText<'a, E: ?Sized>(&'a E);

impl<E: std::fmt::Display + ?Sized> Serialize for DisplayText<'_, E> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self.0)
    }
}

trait LspFailure: Serialize + std::fmt::Display {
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

fn publish_request_failed<E: LspFailure + ?Sized>(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: &E,
) -> std::io::Result<()> {
    publish_failure(out, request, id, -32803, failure)
}

fn publish_query_failed(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: QueryError,
) -> std::io::Result<()> {
    publish_owned_query_failure(out, request, id, -32602, failure)
}

fn publish_query_request_failed(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: Option<Value>,
    failure: QueryError,
) -> std::io::Result<()> {
    publish_owned_query_failure(out, request, id, -32803, failure)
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

fn publish_notification_failure(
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

fn show_error(out: &mut dyn Write, message: &str) -> std::io::Result<()> {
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

fn notify<T: Serialize + ?Sized>(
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

#[cfg(test)]
#[path = "lsp/tests.rs"]
mod tests;
