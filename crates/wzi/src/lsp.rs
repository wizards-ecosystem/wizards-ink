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
mod tests {
    use std::cell::Cell;
    use std::collections::HashMap;
    use std::io::Cursor;

    use serde::Serialize;
    use serde_json::{Value, json};

    use wizc::api::RetireWithRequest;
    use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerRequest};

    use crate::queries::QueryError;
    use crate::serve::tests::{PROGRAM, scratch};

    use super::{
        Cancellations, ClientCapabilities, LspPosition, completion_items, definition_location,
        diagnostic_publications, request_failed, selected_position, to_uri, workspace_edit,
    };

    fn request_profile(work: u64, storage: u64) -> CompilerProfile {
        CompilerLimits {
            work,
            storage,
            ..CompilerLimits::V1
        }
        .validate()
        .unwrap()
    }

    fn assert_owned_text_request_boundary(
        run: impl Fn(&CompilerRequest) -> Result<String, QueryError>,
    ) {
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = run(&baseline).unwrap();
        let usage = baseline.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        baseline.try_publish().unwrap();

        let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
        let actual = run(&exact).unwrap();
        assert_eq!(actual, expected);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();
        drop(actual);

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let request = CompilerRequest::new(request_profile(work, storage));
            let error = run(&request).expect_err("a one-under owner must be refused");
            assert!(matches!(
                error,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            let QueryError::Compiler(error) = error else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    fn stage_changed_document(
        request: &CompilerRequest,
        document_uris: &HashMap<String, String>,
        versions: &HashMap<String, i64>,
        file: &str,
        version: i64,
    ) -> Result<super::StagedDocumentMaps, QueryError> {
        let mut staged = super::copy_document_maps(request, document_uris, versions)?;
        let key = super::version_key_with_request(request, file)?;
        super::insert_version_entry(request, &mut staged, key, version)?;
        Ok(staged)
    }

    fn stage_closed_document(
        request: &CompilerRequest,
        document_uris: &HashMap<String, String>,
        versions: &HashMap<String, i64>,
        file: &str,
    ) -> Result<super::StagedDocumentMaps, QueryError> {
        let mut staged = super::copy_document_maps(request, document_uris, versions)?;
        let key = super::version_key_with_request(request, file)?;
        super::remove_entry(
            request,
            &mut staged.document_uris,
            &mut staged.precharged_entries,
            &key,
        )?;
        super::remove_entry(
            request,
            &mut staged.versions,
            &mut staged.precharged_entries,
            &key,
        )?;
        Ok(staged)
    }

    #[test]
    fn reply_envelopes_have_an_exact_boundary_and_stop_before_the_result() {
        use wizc::compiler_control::{CompilerLimits, CompilerRequest};

        #[derive(Serialize)]
        struct AnswerPayload<'a> {
            answer: &'a str,
        }

        const EXPECTED: &str = r#"{"id":7,"jsonrpc":"2.0","result":{"answer":"Ã©"}}"#;
        let result = AnswerPayload { answer: "Ã©" };
        for bytes in [EXPECTED.len(), EXPECTED.len() - 1] {
            let limits = CompilerLimits {
                answer_bytes: bytes as u64,
                ..CompilerLimits::default()
            };
            let request = CompilerRequest::new(limits.validate().unwrap());
            let prepared = super::prepare_reply(&request, Some(&json!(7)), &result);
            if bytes == EXPECTED.len() {
                let body = prepared.unwrap();
                assert_eq!(body, Some(EXPECTED.to_string()));
                request.try_publish().unwrap();
            } else {
                let error = prepared.unwrap_err();
                let QueryError::Compiler(error) = error else {
                    panic!("the one-under reply must stop at the compiler boundary")
                };
                assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
                assert_eq!(request.try_publish(), Err(error));
            }
        }

        struct Counted<'a>(&'a Cell<u32>);

        impl Serialize for Counted<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                serializer.serialize_str("unadmitted")
            }
        }

        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let visited = Cell::new(0);
        let id = json!(7);
        let result = Counted(&visited);
        let error = super::prepare_json(
            &request,
            &super::Reply {
                id: &id,
                jsonrpc: "2.0",
                result: &result,
            },
        )
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(visited.get(), 0);
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn typed_completion_reaches_answer_admission_and_zero_bytes_stays_sticky() {
        use crate::queries::{QueryAnswer, Service};
        use wizc::compiler_control::{CompilerLimits, CompilerRequest};

        let file = "untitled:large-completion";
        let mut source = String::from("fn main() -> Int {\n");
        for index in 0..128 {
            source.push_str(&format!("    let value{index} = {index}\n"));
        }
        source.push_str("    value127\n}\n");
        let mut service = Service::new();
        service.open_buffer(file, source).unwrap();
        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: 0,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        let error = service
            .call_prepared_with_request(
                &request,
                "symbols",
                &json!({ "file": file, "line": 129, "column": 4 }),
                &[],
                |answer| {
                    let QueryAnswer::Symbols(symbols) = answer else {
                        panic!("symbols query returned the wrong typed answer");
                    };
                    assert!(symbols.len() >= 128, "{} symbols", symbols.len());
                    let items =
                        completion_items(&request, symbols, &[], ClientCapabilities::default())?;
                    let id = json!(7);
                    super::prepare_reply(
                        &request,
                        Some(&id),
                        &super::CompletionReply {
                            is_incomplete: false,
                            items: &items,
                        },
                    )
                },
            )
            .unwrap_err();
        assert!(matches!(
            error,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        assert!(matches!(
            request.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    #[test]
    fn typed_diagnostic_batch_reaches_answer_admission_and_zero_bytes_stays_sticky() {
        use crate::queries::Service;
        use wizc::api::{At, FileDiagnostic};
        use wizc::compiler_control::{CompilerLimits, CompilerRequest};
        use wizc::diagnostics::Diagnostic;
        use wizc::span::Span;

        let file = "untitled:large-publication";
        let mut service = Service::new();
        service
            .open_buffer(file, "fn main() {}\n".to_string())
            .unwrap();
        let diagnostics: Vec<_> = (0..128)
            .map(|_| FileDiagnostic {
                file: file.to_string(),
                start: At { line: 0, column: 0 },
                end: At { line: 0, column: 2 },
                diagnostic: Diagnostic::error("typed", Span::new(0, 2), "typed diagnostic"),
            })
            .collect();
        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: 0,
                ..CompilerLimits::default()
            }
            .validate()
            .unwrap(),
        );
        let publications = diagnostic_publications(
            &request,
            service.view(),
            &HashMap::new(),
            &HashMap::new(),
            &diagnostics,
        )
        .unwrap();
        assert_eq!(publications[0].1.diagnostics.len(), diagnostics.len());
        let error = super::prepare_json(
            &request,
            &super::Notification {
                jsonrpc: "2.0",
                method: "textDocument/publishDiagnostics",
                params: &publications[0].1,
            },
        )
        .unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert!(matches!(
            request.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    #[test]
    fn a_diagnostic_batch_shares_one_answer_limit_and_rolls_back_as_a_whole() {
        use super::{
            DocumentChange, DocumentState, document_entry_count,
            precharge_document_entry_retirement, prepare_documents, prepare_publications,
            version_key,
        };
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
        let expected_request = CompilerRequest::new(CompilerProfile::default());
        let precharged_entries =
            document_entry_count(&expected_request, uris.len(), next_versions.len(), 0).unwrap();
        precharge_document_entry_retirement(&expected_request, precharged_entries).unwrap();
        let prepared = prepare_publications(
            &expected_request,
            expected.view(),
            uris.clone(),
            next_versions.clone(),
            DocumentState::new(&uris, &versions, &published),
            precharged_entries,
        )
        .unwrap();
        assert_eq!(prepared.bodies.len(), 2);
        let exact = prepared
            .bodies
            .iter()
            .map(|body| body.len() as u64)
            .sum::<u64>();
        assert!(exact > prepared.bodies[0].len() as u64);
        expected_request.try_publish().unwrap();
        let request = CompilerRequest::new(
            CompilerLimits {
                answer_bytes: exact - 1,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let rejected =
            stage_changed_document(&request, &uris, &versions, file, 2).and_then(|staged| {
                prepare_documents(
                    &request,
                    &mut service,
                    DocumentChange::Open {
                        file,
                        source: changed,
                    },
                    staged,
                    DocumentState::new(&uris, &versions, &published),
                )
            });
        assert!(matches!(
            rejected,
            Err(QueryError::Compiler(CompilerError::BudgetExceeded { .. }))
        ));
        assert_eq!(
            service.session_of(file).unwrap().source(file).unwrap(),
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
        let prepared = stage_changed_document(&request, &uris, &versions, file, 2)
            .and_then(|staged| {
                prepare_documents(
                    &request,
                    &mut service,
                    DocumentChange::Open {
                        file,
                        source: changed,
                    },
                    staged,
                    DocumentState::new(&uris, &versions, &published),
                )
            })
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
            service.session_of(file).unwrap().source(file).unwrap(),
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
    fn changed_and_closed_document_staging_has_exact_work_and_storage_boundaries() {
        use super::{DocumentChange, DocumentState, prepare_documents, version_key};
        use crate::queries::{QueryError, Service};
        use wizc::compiler_control::{
            CompilerError, CompilerLimits, CompilerProfile, CompilerRequest,
        };

        let profile = |work, storage| {
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };

        for close in [false, true] {
            let file = "untitled:publication-current";
            let original = "fn current() -> Int { 1 }\n";
            let changed = "fn current() -> Int { missing }\n";
            let opened = || {
                let mut service = Service::new();
                service.open_buffer(file, original.to_string()).unwrap();
                let uris: HashMap<String, String> = [(version_key(file), file.to_string())].into();
                let versions: HashMap<String, i64> = [(version_key(file), 1)].into();
                let published = uris.clone();
                (service, uris, versions, published)
            };
            let run = |request: &CompilerRequest,
                       service: &mut Service,
                       uris: &HashMap<String, String>,
                       versions: &HashMap<String, i64>,
                       published: &HashMap<String, String>| {
                let staged = if close {
                    stage_closed_document(request, uris, versions, file)?
                } else {
                    stage_changed_document(request, uris, versions, file, 2)?
                };
                let change = if close {
                    DocumentChange::Close { file }
                } else {
                    DocumentChange::Open {
                        file,
                        source: changed,
                    }
                };
                prepare_documents(
                    request,
                    service,
                    change,
                    staged,
                    DocumentState::new(uris, versions, published),
                )
            };

            let (mut service, mut uris, mut versions, mut published) = opened();
            let request = CompilerRequest::new(CompilerProfile::default());
            let prepared = run(&request, &mut service, &uris, &versions, &published).unwrap();
            let usage = request.usage();
            assert!(usage.work > 0);
            assert!(usage.storage > 0);
            let mut output = Vec::new();
            prepared
                .commit(&mut output, &mut uris, &mut versions, &mut published)
                .unwrap();
            if close {
                assert!(service.session_of(file).is_none());
                assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
            } else {
                assert_eq!(
                    service.session_of(file).unwrap().source(file).unwrap(),
                    Some(changed)
                );
                assert_eq!(versions[&version_key(file)], 2);
            }

            let (mut service, mut uris, mut versions, mut published) = opened();
            let request = CompilerRequest::new(profile(usage.work, usage.storage));
            let prepared = run(&request, &mut service, &uris, &versions, &published).unwrap();
            assert_eq!(request.usage(), usage);
            let mut output = Vec::new();
            prepared
                .commit(&mut output, &mut uris, &mut versions, &mut published)
                .unwrap();
            if close {
                assert!(service.session_of(file).is_none());
                assert!(uris.is_empty() && versions.is_empty() && published.is_empty());
            } else {
                assert_eq!(
                    service.session_of(file).unwrap().source(file).unwrap(),
                    Some(changed)
                );
                assert_eq!(versions[&version_key(file)], 2);
            }

            for (work, storage) in [
                (usage.work - 1, CompilerLimits::V1.storage),
                (CompilerLimits::V1.work, usage.storage - 1),
            ] {
                let (mut service, uris, versions, published) = opened();
                let original_uris = uris.clone();
                let original_versions = versions.clone();
                let original_published = published.clone();
                let uri_capacity = uris.capacity();
                let version_capacity = versions.capacity();
                let published_capacity = published.capacity();
                let revision = service.session_of(file).unwrap().revision(file);
                let request = CompilerRequest::new(profile(work, storage));
                let failure = run(&request, &mut service, &uris, &versions, &published)
                    .err()
                    .expect("a one-under limit must refuse publication");
                assert!(matches!(
                    failure,
                    QueryError::Compiler(CompilerError::BudgetExceeded { .. })
                ));
                assert_eq!(service.sessions().count(), 1);
                assert_eq!(
                    service.session_of(file).unwrap().source(file).unwrap(),
                    Some(original)
                );
                assert_eq!(service.session_of(file).unwrap().revision(file), revision);
                assert_eq!(uris, original_uris);
                assert_eq!(versions, original_versions);
                assert_eq!(published, original_published);
                assert_eq!(uris.capacity(), uri_capacity);
                assert_eq!(versions.capacity(), version_capacity);
                assert_eq!(published.capacity(), published_capacity);
                assert_eq!(
                    run(&request, &mut service, &uris, &versions, &published)
                        .err()
                        .expect("the refusal must be sticky"),
                    failure
                );
                let QueryError::Compiler(error) = failure else {
                    unreachable!()
                };
                assert_eq!(request.try_publish(), Err(error));
            }
        }
    }

    #[test]
    fn cancelling_a_ready_change_or_close_keeps_documents_and_publications() {
        use super::{
            DocumentChange, DocumentState, StagedDocumentMaps, prepare_documents,
            prepare_publications, version_key,
        };
        use crate::queries::{QueryError, Service};
        use wizc::compiler_control::{
            CompilerError, CompilerProfile, CompilerRequest, CompilerUsage,
        };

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
            let original_uris = uris.clone();
            let original_versions = versions.clone();
            let original_published = published.clone();
            let uri_capacity = uris.capacity();
            let version_capacity = versions.capacity();
            let published_capacity = published.capacity();
            let revision = service.session_of(file).unwrap().revision(file);
            let request = CompilerRequest::new(CompilerProfile::default());
            let staged = if close {
                stage_closed_document(&request, &uris, &versions, file).unwrap()
            } else {
                stage_changed_document(&request, &uris, &versions, file, 2).unwrap()
            };
            let StagedDocumentMaps {
                document_uris: next_uris,
                versions: next_versions,
                precharged_entries,
                ..
            } = staged;
            let cancel = request.cancel_handle();
            let ready_usage = Cell::new(None::<CompilerUsage>);
            let prepare = |view: crate::queries::WorkspaceView<'_>| {
                let prepared = prepare_publications(
                    &request,
                    view,
                    next_uris,
                    next_versions,
                    DocumentState::new(&uris, &versions, &published),
                    precharged_entries,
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
                ready_usage.set(Some(request.usage()));
                assert!(cancel.cancel());
                Ok(prepared)
            };
            let rejected = if close {
                service.close_view_prepared_with_request(&request, file, prepare)
            } else {
                let source = request.copy_text(changed).unwrap();
                service.open_buffer_view_prepared_with_request(&request, file, source, prepare)
            };
            assert!(matches!(
                rejected,
                Err(QueryError::Compiler(CompilerError::Cancelled))
            ));
            assert_eq!(ready_usage.get(), Some(request.usage()));
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(original)
            );
            assert_eq!(service.session_of(file).unwrap().revision(file), revision);
            assert_eq!(uris, original_uris);
            assert_eq!(versions, original_versions);
            assert_eq!(published, original_published);
            assert_eq!(uris.capacity(), uri_capacity);
            assert_eq!(versions.capacity(), version_capacity);
            assert_eq!(published.capacity(), published_capacity);
            assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));

            let request = CompilerRequest::new(CompilerProfile::default());
            let staged = if close {
                stage_closed_document(&request, &uris, &versions, file).unwrap()
            } else {
                stage_changed_document(&request, &uris, &versions, file, 2).unwrap()
            };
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
                staged,
                DocumentState::new(&uris, &versions, &published),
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
                    service.session_of(file).unwrap().source(file).unwrap(),
                    Some(changed)
                );
                assert_eq!(versions[&version_key(file)], 2);
            }
        }
    }

    #[test]
    fn did_change_and_save_retire_staged_maps_when_reload_fails() {
        const MAIN: &str = "import shared as shared\nfn main() -> Int { shared.value() }\n";
        const ORIGINAL: &str = "pub fn value() -> Int { 1 }\n";
        const MISSING: &str = "import absent as absent\npub fn value() -> Int { absent.value() }\n";

        let root = std::env::temp_dir().join(format!(
            "wzi-lsp-reload-load-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let main = root.join("main.wzi");
        let shared = root.join("shared.wzi");
        let file = shared.display().to_string();
        let key = super::version_key(&file);

        let opened = || {
            std::fs::write(&main, MAIN).unwrap();
            std::fs::write(&shared, ORIGINAL).unwrap();
            let mut service = crate::queries::Service::new();
            service
                .call("open", &json!({ "file": main.display().to_string() }))
                .unwrap();
            service.open_buffer(&file, ORIGINAL.to_string()).unwrap();
            std::fs::remove_file(&main).unwrap();
            let uris = HashMap::from([(key.clone(), to_uri(&file))]);
            let versions = HashMap::from([(key.clone(), 1)]);
            let published = uris.clone();
            (service, uris, versions, published)
        };
        let run = |request: &CompilerRequest,
                   service: &mut crate::queries::Service,
                   uris: &HashMap<String, String>,
                   versions: &HashMap<String, i64>,
                   published: &HashMap<String, String>,
                   save: bool| {
            let next = (|| {
                let mut staged = super::copy_document_maps(request, uris, versions)?;
                if !save {
                    let key = super::version_key_with_request(request, &file)?;
                    super::insert_version_entry(request, &mut staged, key, 2)?;
                }
                Ok::<_, QueryError>(staged)
            })();
            let prepared = next.and_then(|staged| {
                super::prepare_documents(
                    request,
                    service,
                    super::DocumentChange::Open {
                        file: &file,
                        source: MISSING,
                    },
                    staged,
                    super::DocumentState::new(uris, versions, published),
                )
            });
            let failure = match prepared {
                Ok(_) => panic!("a reload with a missing import must fail"),
                Err(failure) => failure,
            };
            let load = matches!(&failure, QueryError::Compiler(CompilerError::Load(_)));
            let mut out = Vec::new();
            super::publish_notification_failure(
                &mut out,
                request,
                if save {
                    "document save reload failed"
                } else {
                    "document reload failed"
                },
                failure,
            )
            .unwrap();
            (out, load)
        };

        for save in [false, true] {
            let (mut service, uris, versions, published) = opened();
            let measured = CompilerRequest::new(CompilerProfile::default());
            let (expected, load) = run(&measured, &mut service, &uris, &versions, &published, save);
            assert!(load, "the real reload must produce a Load error");
            assert!(
                unframe(&expected)[0]["params"]["message"]
                    .as_str()
                    .is_some_and(|message| message.contains("reload failed"))
            );
            let usage = measured.usage();
            assert!(usage.work > 0);
            assert!(usage.storage > 0);
            assert!(matches!(
                measured.try_publish(),
                Err(CompilerError::Load(_))
            ));
            assert_eq!(
                service.session_of(&file).unwrap().source(&file).unwrap(),
                Some(ORIGINAL)
            );

            let (mut service, uris, versions, published) = opened();
            let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
            assert_eq!(
                run(&exact, &mut service, &uris, &versions, &published, save,),
                (expected, true)
            );
            assert_eq!(exact.usage(), usage);
            assert!(matches!(exact.try_publish(), Err(CompilerError::Load(_))));
            assert_eq!(
                service.session_of(&file).unwrap().source(&file).unwrap(),
                Some(ORIGINAL)
            );

            for (work, storage) in [
                (usage.work - 1, CompilerLimits::V1.storage),
                (CompilerLimits::V1.work, usage.storage - 1),
            ] {
                let (mut service, uris, versions, published) = opened();
                let request = CompilerRequest::new(request_profile(work, storage));
                let (out, _) = run(&request, &mut service, &uris, &versions, &published, save);
                assert_eq!(unframe(&out)[0]["method"], "window/showMessage");
                assert!(matches!(
                    request.try_publish(),
                    Err(CompilerError::BudgetExceeded { .. })
                ));
                assert_eq!(
                    service.session_of(&file).unwrap().source(&file).unwrap(),
                    Some(ORIGINAL)
                );
            }
        }
        std::fs::remove_dir_all(root).unwrap();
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
    fn no_id_query_failures_retire_active_messages_and_preserve_sticky_stops() {
        let mut out = Vec::new();
        let active = CompilerRequest::new(CompilerProfile::default());
        let failure = super::request_error(&active, format_args!("invalid notification"));
        let construction = active.usage();
        super::publish_query_failed(&mut out, &active, None, failure).unwrap();
        assert!(out.is_empty());
        assert_eq!(active.usage().work, construction.work + 1);
        assert_eq!(active.try_publish(), Err(CompilerError::Invalidated));

        let sticky = CompilerRequest::new(CompilerProfile::default());
        let error = sticky.fail(CompilerError::Cancelled);
        super::publish_query_failed(&mut out, &sticky, None, QueryError::Compiler(error.clone()))
            .unwrap();
        assert!(out.is_empty());
        assert_eq!(sticky.try_publish(), Err(error));
    }

    #[test]
    fn notification_failures_retire_owned_errors_and_preserve_sticky_stops() {
        let mut out = Vec::new();
        let active = CompilerRequest::new(CompilerProfile::default());
        let failure = super::request_error(&active, format_args!("invalid notification"));
        super::publish_notification_failure(&mut out, &active, "document was not changed", failure)
            .unwrap();
        let messages = unframe(&out);
        assert_eq!(messages[0]["method"], "window/showMessage");
        assert_eq!(
            messages[0]["params"]["message"],
            "Wizzy: document was not changed: invalid notification"
        );
        assert_eq!(active.try_publish(), Err(CompilerError::Invalidated));

        let load = CompilerRequest::new(CompilerProfile::default());
        let failure = wizc::project::LoadError::missing_buffer_with_request(&load, "main.wzi")
            .map(|error| QueryError::Compiler(CompilerError::Load(error)))
            .unwrap();
        super::publish_notification_failure(
            &mut Vec::new(),
            &load,
            "document reload failed",
            failure,
        )
        .unwrap();
        assert_eq!(load.try_publish(), Err(CompilerError::Invalidated));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let failure = super::request_error(&cancelled, format_args!("invalid notification"));
        assert!(cancelled.cancel_handle().cancel());
        super::publish_notification_failure(
            &mut Vec::new(),
            &cancelled,
            "document was not changed",
            failure,
        )
        .unwrap();
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::V1
        };
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let failure = super::request_error(&refused, format_args!("invalid notification"));
        super::publish_notification_failure(
            &mut Vec::new(),
            &refused,
            "document was not changed",
            failure,
        )
        .unwrap();
        assert!(matches!(
            refused.try_publish(),
            Err(CompilerError::BudgetExceeded { .. })
        ));
    }

    #[test]
    fn metered_failures_keep_object_data_and_omit_string_data() {
        let mut out = Vec::new();
        let request = CompilerRequest::new(CompilerProfile::default());
        super::publish_request_failed(
            &mut out,
            &request,
            Some(json!(4)),
            &QueryError::Compiler(CompilerError::Cancelled),
        )
        .unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        super::publish_request_failed(&mut out, &request, Some(json!(5)), "no such position")
            .unwrap();

        let out = unframe(&out);
        assert_eq!(reply(&out, 4)["error"]["code"], -32800);
        assert_eq!(
            reply(&out, 4)["error"]["data"]["code"],
            "compiler-cancelled"
        );
        assert_eq!(
            reply(&out, 4)["error"]["message"],
            "compiler operation cancelled"
        );
        assert_eq!(reply(&out, 5)["error"]["code"], -32803);
        assert!(reply(&out, 5)["error"].get("data").is_none());
        assert_eq!(reply(&out, 5)["error"]["message"], "no such position");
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
        use wizc::api::{FileRename, WorkspaceChange, WorkspaceEdits};
        use wizc::diagnostics::TextEdit;
        use wizc::span::Span;

        let path = "untitled:atomic-rename.wzi";
        let mut service = crate::queries::Service::new();
        service
            .open_buffer(path, PROGRAM.to_string())
            .expect("open buffer");
        let versions = std::collections::HashMap::new();
        let uris = std::collections::HashMap::new();
        let valid_group = || WorkspaceEdits {
            file: path.to_string(),
            revision: 0,
            edits: vec![TextEdit {
                span: Span::new(0, 2),
                replacement: "fn".to_string(),
            }],
        };
        let cases = vec![
            (
                WorkspaceChange {
                    edits: vec![
                        valid_group(),
                        WorkspaceEdits {
                            file: "untitled:unknown.wzi".to_string(),
                            revision: 0,
                            edits: vec![],
                        },
                    ],
                    renames: vec![],
                },
                "unknown file",
            ),
            (
                WorkspaceChange {
                    edits: vec![WorkspaceEdits {
                        file: path.to_string(),
                        revision: 0,
                        edits: vec![TextEdit {
                            span: Span::new(0, u32::MAX),
                            replacement: "fn".to_string(),
                        }],
                    }],
                    renames: vec![],
                },
                "ends outside",
            ),
            (
                WorkspaceChange {
                    edits: vec![WorkspaceEdits {
                        file: path.to_string(),
                        revision: 0,
                        edits: vec![TextEdit {
                            span: Span::new(2, 1),
                            replacement: "fn".to_string(),
                        }],
                    }],
                    renames: vec![],
                },
                "reversed byte span",
            ),
            (
                WorkspaceChange {
                    edits: vec![WorkspaceEdits {
                        file: path.to_string(),
                        revision: 1,
                        edits: vec![],
                    }],
                    renames: vec![],
                },
                "stale revision",
            ),
            (
                WorkspaceChange {
                    edits: vec![WorkspaceEdits {
                        file: path.to_string(),
                        revision: 0,
                        edits: vec![
                            TextEdit {
                                span: Span::new(0, 2),
                                replacement: "fn".to_string(),
                            },
                            TextEdit {
                                span: Span::new(1, 3),
                                replacement: "xx".to_string(),
                            },
                        ],
                    }],
                    renames: vec![],
                },
                "overlap",
            ),
            (
                WorkspaceChange {
                    edits: vec![valid_group(), valid_group()],
                    renames: vec![],
                },
                "more than one edit group",
            ),
        ];
        for (change, expected) in cases {
            let request = CompilerRequest::new(CompilerProfile::default());
            let error = workspace_edit(
                &request,
                &service,
                &versions,
                &uris,
                ClientCapabilities::default(),
                &change,
            )
            .err()
            .expect("invalid compiler output must abort the rename");
            assert!(error.to_string().contains(expected), "{error:?}");
            crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
            request.try_publish().unwrap();
        }

        let malformed_rename = WorkspaceChange {
            edits: vec![valid_group()],
            renames: vec![FileRename {
                old_file: "untitled:unknown.wzi".to_string(),
                new_file: "untitled:new.wzi".to_string(),
                revision: 0,
            }],
        };
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = workspace_edit(
            &request,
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
        .err()
        .expect("an unknown file operation must abort the rename");
        assert!(error.to_string().contains("unknown file"), "{error:?}");
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn contextual_workspace_errors_have_exact_and_abnormal_retirement_boundaries() {
        use wizc::api::{FileRename, WorkspaceChange, WorkspaceEdits};

        let service = crate::queries::Service::new();
        let versions = std::collections::HashMap::new();
        let uris = std::collections::HashMap::new();
        let cases = [
            (
                WorkspaceChange {
                    edits: vec![WorkspaceEdits {
                        file: "untitled:unknown-edit.wzi".to_string(),
                        revision: 0,
                        edits: Vec::new(),
                    }],
                    renames: Vec::new(),
                },
                ClientCapabilities::default(),
                "rename edit group refers to unknown file",
            ),
            (
                WorkspaceChange {
                    edits: Vec::new(),
                    renames: vec![FileRename {
                        old_file: "untitled:unknown-rename.wzi".to_string(),
                        new_file: "untitled:new.wzi".to_string(),
                        revision: 0,
                    }],
                },
                ClientCapabilities {
                    document_changes: true,
                    rename_files: true,
                    ..ClientCapabilities::default()
                },
                "file rename refers to unknown file",
            ),
        ];

        for (change, capabilities, expected) in cases {
            let run = |request: &CompilerRequest| {
                let error =
                    workspace_edit(request, &service, &versions, &uris, capabilities, &change)
                        .err()
                        .expect("the unknown document must be rejected");
                if matches!(&error, QueryError::Request(_)) {
                    assert!(error.to_string().contains(expected), "{error:?}");
                }
                crate::queries::prepare_query_error(request, error, |_| Ok(()))
            };

            let measured = CompilerRequest::new(CompilerProfile::default());
            run(&measured).unwrap();
            let usage = measured.usage();
            assert!(usage.work > 0);
            assert!(usage.storage > 0);
            measured.try_publish().unwrap();

            let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
            run(&exact).unwrap();
            assert_eq!(exact.usage(), usage);
            exact.try_publish().unwrap();

            for (work, storage) in [
                (usage.work - 1, usage.storage),
                (usage.work, usage.storage - 1),
            ] {
                let refused = CompilerRequest::new(request_profile(work, storage));
                let error = run(&refused).unwrap_err();
                assert!(matches!(
                    error,
                    QueryError::Compiler(CompilerError::BudgetExceeded { .. })
                ));
                let QueryError::Compiler(error) = error else {
                    panic!("one-under contextual error was not a compiler refusal")
                };
                assert_eq!(refused.try_publish(), Err(error));
            }
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let original = crate::queries::request_error(&cancelled, format_args!("unknown file"));
        let before = cancelled.usage();
        assert!(cancelled.cancel_handle().cancel());
        let error = super::contextualize_request_error(
            &cancelled,
            original,
            format_args!("contextual unknown file"),
        );
        assert_eq!(error, QueryError::Compiler(CompilerError::Cancelled));
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn baseline_workspace_edits_have_exact_work_and_storage_boundaries() {
        use wizc::api::{WorkspaceChange, WorkspaceEdits};
        use wizc::compiler_control::{CompilerError, CompilerLimits};
        use wizc::diagnostics::TextEdit;
        use wizc::span::Span;

        let file = "untitled:budgeted-workspace-edit.wzi";
        let source = "fn main() {}\n";
        let mut service = crate::queries::Service::new();
        service.open_buffer(file, source.to_string()).unwrap();
        let versions = std::collections::HashMap::new();
        let uris = std::collections::HashMap::new();
        let change = WorkspaceChange {
            edits: vec![WorkspaceEdits {
                file: file.to_string(),
                revision: 0,
                edits: vec![TextEdit {
                    span: Span::new(0, 2),
                    replacement: "fn".to_string(),
                }],
            }],
            renames: vec![],
        };
        let run = |request: &CompilerRequest| {
            workspace_edit(
                request,
                &service,
                &versions,
                &uris,
                ClientCapabilities::default(),
                &change,
            )
        };

        let request = CompilerRequest::new(CompilerProfile::default());
        let edit = run(&request).unwrap();
        let expected = serde_json::to_value(&edit).unwrap();
        let usage = request.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert_eq!(
            expected["changes"][file][0]["newText"],
            serde_json::Value::String("fn".to_string())
        );
        request.try_publish().unwrap();
        drop(edit);

        let profile = |work, storage| {
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let request = CompilerRequest::new(profile(usage.work, usage.storage));
        let edit = run(&request).unwrap();
        assert_eq!(serde_json::to_value(&edit).unwrap(), expected);
        assert_eq!(request.usage(), usage);
        request.try_publish().unwrap();
        drop(edit);

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let request = CompilerRequest::new(profile(work, storage));
            let failure = run(&request)
                .err()
                .expect("a one-under request must refuse the edit");
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(service.sessions().count(), 1);
            assert_eq!(
                service.session_of(file).unwrap().source(file).unwrap(),
                Some(source)
            );
            assert_eq!(
                run(&request).err().expect("the refusal must be sticky"),
                failure
            );
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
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

        let mut service = crate::queries::Service::new();
        service
            .call("open", &json!({ "root": root.display().to_string() }))
            .expect("project opens");
        let params = json!({
            "textDocument": { "uri": to_uri(&models.display().to_string()) },
            "position": { "line": 0, "character": 0 },
            "newName": "entities",
        });
        let request = CompilerRequest::new(CompilerProfile::default());
        let change = super::rename_at(&request, &service, &params).expect("module rename");
        let mut output = Vec::new();
        super::publish_temporary_reply(
            &mut output,
            &request,
            Some(json!(2)),
            change,
            |change, id| {
                let edit = workspace_edit(
                    &request,
                    &service,
                    &HashMap::new(),
                    &HashMap::new(),
                    ClientCapabilities {
                        document_changes: true,
                        ..ClientCapabilities::default()
                    },
                    change,
                )?;
                super::prepare_reply(&request, id, &edit)
            },
        )
        .unwrap();
        let output = unframe(&output);
        assert_eq!(reply(&output, 2)["error"]["code"], -32803);
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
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
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = match selected_position(&request, &service, &position) {
            Ok(_) => panic!("a position inside a UTF-16 surrogate pair must be rejected"),
            Err(error) => error,
        };
        assert!(matches!(&error, QueryError::Request(_)));
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();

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
    fn invalid_typed_query_locations_never_become_plausible_editor_answers() {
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

        let definition_request = CompilerRequest::new(CompilerProfile::default());
        let error = match definition_location(
            &definition_request,
            &service,
            &uris,
            &wizc::api::Location {
                file: path.to_string(),
                span: wizc::span::Span::new(0, u32::MAX),
                start: wizc::api::At { line: 0, column: 0 },
                end: wizc::api::At { line: 0, column: 0 },
            },
        ) {
            Ok(_) => panic!("an invalid definition span must be rejected"),
            Err(error) => error,
        };
        let QueryError::Compiler(error) = error else {
            panic!("an invalid compiler location must remain a compiler failure")
        };
        assert_eq!(error, CompilerError::Invalidated);
        assert_eq!(definition_request.try_publish(), Err(error));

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
        let rendered: Vec<_> = publications
            .iter()
            .map(|(key, publication)| {
                (
                    key.clone(),
                    serde_json::to_value(publication).expect("diagnostic publication"),
                )
            })
            .collect();
        let range = json!({
            "start": { "line": 0, "character": 3 },
            "end": { "line": 0, "character": 6 },
        });
        assert_eq!(
            rendered,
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
        drop(publications);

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
        use wizc::api::{Fit, Symbol, SymbolKind};

        let symbols = [
            Symbol {
                name: "answer".to_string(),
                kind: SymbolKind::Constant,
                ty: None,
                assignable: false,
                effects: vec![],
                declared_at: None,
            },
            Symbol {
                name: "Point".to_string(),
                kind: SymbolKind::Struct,
                ty: Some("Point".to_string()),
                assignable: false,
                effects: vec![],
                declared_at: None,
            },
        ];
        let ranked = [Fit {
            text: "answer".to_string(),
            kind: "exact",
            ty: "Int".to_string(),
            effects: vec![],
        }];
        let request = CompilerRequest::new(CompilerProfile::default());
        let baseline =
            completion_items(&request, &symbols, &ranked, ClientCapabilities::default()).unwrap();
        assert_eq!(baseline[0].kind, 12);
        assert_eq!(baseline[1].kind, 7);
        assert!(baseline[0].detail.is_none());
        assert!(baseline[0].preselect.is_none());

        let extended = completion_items(
            &request,
            &symbols,
            &ranked,
            ClientCapabilities {
                completion_preselect: true,
                completion_kind_mask: u32::MAX,
                ..ClientCapabilities::default()
            },
        )
        .unwrap();
        assert_eq!(extended[0].kind, 21);
        assert_eq!(extended[1].kind, 22);
        assert_eq!(extended[0].preselect, Some(true));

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
        let items = completion_items(&request, &symbols, &[], vendor_extended).unwrap();
        assert_eq!(items[0].kind, 21);
        assert_eq!(items[1].kind, 7);
        request.try_publish().unwrap();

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
    fn initialize_projection_has_exact_request_boundaries() {
        use wizc::compiler_control::{CompilerLimits, CompilerUsage};

        let project = std::env::temp_dir().join(format!(
            "wzi-lsp-initialize-boundary-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(project.join("src")).expect("project source directory");
        std::fs::write(project.join("src/main.wzi"), PROGRAM).expect("project entry");
        let root_uri = to_uri(&project.to_string_lossy());
        let params = json!({
            "rootUri": root_uri,
            "capabilities": {
                "general": { "positionEncodings": ["utf-8", "utf-16"] },
                "workspace": {
                    "workspaceEdit": {
                        "documentChanges": true,
                        "resourceOperations": ["create", "rename"],
                    },
                },
                "textDocument": {
                    "codeAction": {
                        "codeActionLiteralSupport": {
                            "codeActionKind": { "valueSet": ["", "quickfix"] },
                        },
                    },
                    "completion": {
                        "completionItem": { "preselectSupport": true },
                        "completionItemKind": { "valueSet": [1, 7, 21, 118115] },
                    },
                },
            },
        });
        let run = |request: &CompilerRequest, service: &mut crate::queries::Service| {
            let capabilities = ClientCapabilities::from_initialize_with_request(request, &params)?;
            let root = super::root_path_with_request(request, &params)?
                .expect("the fixture declares a root");
            let id = json!(7);
            let result = super::initialize_result(capabilities);
            let (response, warning) =
                super::prepare_initialize(request, service, Some(&root), Some(&id), &result)?;
            Ok::<_, QueryError>((
                (
                    capabilities.document_changes,
                    capabilities.rename_files,
                    capabilities.code_action_literals,
                    capabilities.completion_preselect,
                    capabilities.completion_kind_mask,
                ),
                root,
                response.expect("initialize request response"),
                warning,
            ))
        };

        let mut service = crate::queries::Service::new();
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = run(&baseline, &mut service).unwrap();
        let usage = baseline.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert!(usage.answer_bytes > 0);
        assert_eq!(service.sessions().count(), 1);
        assert!(!baseline.cancel_handle().cancel());
        assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

        let profile = |work, storage, answer_bytes| {
            CompilerLimits {
                work,
                storage,
                answer_bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let mut service = crate::queries::Service::new();
        let exact = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
        assert_eq!(run(&exact, &mut service).unwrap(), expected);
        assert_eq!(exact.usage(), usage);
        assert_eq!(service.sessions().count(), 1);
        assert!(!exact.cancel_handle().cancel());
        assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

        for (work, storage, answer_bytes) in [
            (
                usage.work - 1,
                CompilerLimits::V1.storage,
                CompilerLimits::V1.answer_bytes,
            ),
            (
                CompilerLimits::V1.work,
                usage.storage - 1,
                CompilerLimits::V1.answer_bytes,
            ),
            (
                CompilerLimits::V1.work,
                CompilerLimits::V1.storage,
                usage.answer_bytes - 1,
            ),
        ] {
            let mut service = crate::queries::Service::new();
            let request = CompilerRequest::new(profile(work, storage, answer_bytes));
            let failure = run(&request, &mut service).expect_err("initialization must be refused");
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(
                run(&request, &mut service).expect_err("failure must be sticky"),
                failure
            );
            assert_eq!(service.sessions().count(), 0);
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let mut service = crate::queries::Service::new();
        let cancelled =
            CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled, &mut service),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(service.sessions().count(), 0);
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
        std::fs::remove_dir_all(project).expect("remove scratch project");
    }

    #[test]
    fn initialize_recovers_from_root_load_errors_at_exact_boundaries() {
        use wizc::compiler_control::{CompilerLimits, CompilerUsage};

        let project = std::env::temp_dir().join(format!(
            "wzi-lsp-initialize-load-error-{}-{}",
            std::process::id(),
            std::thread::current()
                .name()
                .unwrap_or("test")
                .replace("::", "_")
        ));
        let _ = std::fs::remove_dir_all(&project);
        std::fs::create_dir_all(&project).expect("empty project directory");
        let root = project.display().to_string();
        let id = json!(7);
        let result = json!({ "capabilities": {} });
        let run = |request: &CompilerRequest, service: &mut crate::queries::Service| {
            super::prepare_initialize(request, service, Some(&root), Some(&id), &result)
        };

        let mut service = crate::queries::Service::new();
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = run(&baseline, &mut service).expect("load error becomes a warning");
        let usage = baseline.usage();
        assert!(expected.0.is_some());
        assert!(
            expected
                .1
                .as_deref()
                .is_some_and(|warning| warning.contains("workspace was not loaded")
                    && warning.contains("no .wzi files"))
        );
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert!(usage.answer_bytes > 0);
        assert_eq!(service.sessions().count(), 0);
        assert!(!baseline.cancel_handle().cancel());
        assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

        let profile = |work, storage, answer_bytes| {
            CompilerLimits {
                work,
                storage,
                answer_bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let mut service = crate::queries::Service::new();
        let exact = CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
        assert_eq!(
            run(&exact, &mut service).expect("exact request succeeds"),
            expected
        );
        assert_eq!(exact.usage(), usage);
        assert_eq!(service.sessions().count(), 0);
        assert!(!exact.cancel_handle().cancel());
        assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

        for (work, storage, answer_bytes) in [
            (
                usage.work - 1,
                CompilerLimits::V1.storage,
                CompilerLimits::V1.answer_bytes,
            ),
            (
                CompilerLimits::V1.work,
                usage.storage - 1,
                CompilerLimits::V1.answer_bytes,
            ),
            (
                CompilerLimits::V1.work,
                CompilerLimits::V1.storage,
                usage.answer_bytes - 1,
            ),
        ] {
            let mut service = crate::queries::Service::new();
            let request = CompilerRequest::new(profile(work, storage, answer_bytes));
            let failure = run(&request, &mut service).expect_err("one-under request is refused");
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert_eq!(
                run(&request, &mut service).expect_err("failure is sticky"),
                failure
            );
            assert_eq!(service.sessions().count(), 0);
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let mut service = crate::queries::Service::new();
        let cancelled =
            CompilerRequest::new(profile(usage.work, usage.storage, usage.answer_bytes));
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            run(&cancelled, &mut service),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(service.sessions().count(), 0);
        assert_eq!(cancelled.usage(), CompilerUsage::default());
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let terminal = CompilerRequest::new(CompilerProfile::default());
        let error = match wizc::api::Session::open_project_with_request(&terminal, &project) {
            Ok(_) => panic!("ordinary project loads must remain terminal"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::Load(_)));
        assert_eq!(terminal.poll(), Err(error.clone()));
        assert_eq!(terminal.try_publish(), Err(error));

        std::fs::remove_dir_all(project).expect("remove scratch project");
    }

    #[test]
    fn request_arithmetic_overflow_is_a_sticky_compiler_failure() {
        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            super::request_capacity(&request, usize::MAX, 1),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
        assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            super::request_work_sum(&request, u64::MAX, 1),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
        assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));

        let request = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            super::request_work_product(&request, u64::MAX, 2),
            Err(CompilerError::AllocationFailed)
        );
        assert_eq!(request.poll(), Err(CompilerError::AllocationFailed));
        assert_eq!(request.try_publish(), Err(CompilerError::AllocationFailed));
    }

    #[test]
    fn completion_projection_has_exact_work_and_storage_boundaries() {
        use wizc::api::{Fit, Symbol, SymbolKind};
        use wizc::compiler_control::CompilerLimits;

        let symbols = [Symbol {
            name: "answer".to_string(),
            kind: SymbolKind::Constant,
            ty: Some("Int".to_string()),
            assignable: false,
            effects: vec![],
            declared_at: None,
        }];
        let ranked = [Fit {
            text: "answer()".to_string(),
            kind: "exact",
            ty: "Int".to_string(),
            effects: vec![],
        }];
        let run = |request: &CompilerRequest| {
            completion_items(request, &symbols, &ranked, ClientCapabilities::default())
        };
        let baseline = CompilerRequest::new(CompilerProfile::default());
        let items = run(&baseline).unwrap();
        let expected = serde_json::to_value(&items).unwrap();
        let usage = baseline.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        baseline.try_publish().unwrap();

        let profile = |work, storage| {
            CompilerLimits {
                work,
                storage,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let exact = CompilerRequest::new(profile(usage.work, usage.storage));
        let items = run(&exact).unwrap();
        assert_eq!(serde_json::to_value(&items).unwrap(), expected);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for (work, storage) in [
            (0, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, 0),
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let request = CompilerRequest::new(profile(work, storage));
            let failure = run(&request).err().expect("projection must be refused");
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            assert!(request.usage().work <= work);
            assert!(request.usage().storage <= storage);
            assert_eq!(run(&request).err(), Some(failure.clone()));
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn fitting_retires_the_hole_while_transferring_fits_at_exact_boundaries() {
        const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";
        let file = "untitled:owned-fits";
        let mut service = crate::queries::Service::new();
        service.open_buffer(file, HALF.to_string()).unwrap();
        let position = LspPosition {
            path: file.to_string(),
            line: 11,
            character: 21,
        };
        let run = |request: &CompilerRequest| super::fitting(request, &service, &position);

        let measured = CompilerRequest::new(CompilerProfile::default());
        let fits = run(&measured).unwrap();
        let expected = serde_json::to_value(&fits).unwrap();
        assert!(!fits.is_empty());
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
        let fits = run(&exact).unwrap();
        assert_eq!(serde_json::to_value(&fits).unwrap(), expected);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let request = CompilerRequest::new(request_profile(work, storage));
            let failure = match run(&request) {
                Ok(_) => panic!("a one-under fitting query must be refused"),
                Err(failure) => failure,
            };
            assert!(matches!(
                failure,
                QueryError::Compiler(CompilerError::BudgetExceeded { .. })
            ));
            let QueryError::Compiler(error) = failure else {
                unreachable!()
            };
            assert_eq!(request.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert!(matches!(
            run(&cancelled),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        ));
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn projected_query_owners_retire_before_lsp_publication() {
        const HALF: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn label() -> String {\n    \"x\"\n}\n\nfn main() uses io {\n    let n = 3\n    let s = \"y\"\n    let total: Int = \n    print(\"{total}{s}{label()}\")\n}\n";

        fn assert_boundary(run: impl Fn(&CompilerRequest) -> Vec<u8>) {
            let measured = CompilerRequest::new(CompilerProfile::default());
            let expected = run(&measured);
            assert!(reply(&unframe(&expected), 7)["result"].is_object());
            let usage = measured.usage();
            assert!(usage.work > 0);
            assert!(usage.storage > 0);
            assert_eq!(measured.try_publish(), Err(CompilerError::Invalidated));

            let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
            assert_eq!(run(&exact), expected);
            assert_eq!(exact.usage(), usage);
            assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

            for (work, storage) in [
                (usage.work - 1, CompilerLimits::V1.storage),
                (CompilerLimits::V1.work, usage.storage - 1),
            ] {
                let request = CompilerRequest::new(request_profile(work, storage));
                let out = unframe(&run(&request));
                assert!(reply(&out, 7)["error"].is_object());
                assert!(matches!(
                    request.try_publish(),
                    Err(CompilerError::BudgetExceeded { .. })
                ));
            }

            let cancelled = CompilerRequest::new(CompilerProfile::default());
            assert!(cancelled.cancel_handle().cancel());
            let out = unframe(&run(&cancelled));
            assert_eq!(reply(&out, 7)["error"]["code"], -32800);
            assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
        }

        let file = "untitled:projected-query-owners";
        let mut service = crate::queries::Service::new();
        service.open_buffer(file, PROGRAM.to_string()).unwrap();
        let position = LspPosition {
            path: file.to_string(),
            line: 5,
            character: 17,
        };
        assert_boundary(|request| {
            let found =
                selected_position(request, &service, &position).and_then(|(session, offset)| {
                    session
                        .hover_with_request(request, &position.path, offset)
                        .map_err(QueryError::from)
                });
            let mut out = Vec::new();
            match found {
                Ok(Some(hover)) => super::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    hover,
                    |hover, id| {
                        super::prepare_reply(
                            request,
                            id,
                            &super::HoverReply {
                                contents: super::MarkupContent {
                                    kind: "markdown",
                                    value: super::HoverText(hover),
                                },
                            },
                        )
                    },
                )
                .unwrap(),
                Ok(None) => super::publish_reply(&mut out, request, Some(json!(7)), ()).unwrap(),
                Err(error) => {
                    super::publish_query_failed(&mut out, request, Some(json!(7)), error).unwrap()
                }
            }
            out
        });

        let uris = HashMap::new();
        assert_boundary(|request| {
            let found =
                selected_position(request, &service, &position).and_then(|(session, offset)| {
                    session
                        .definition_with_request(request, &position.path, offset)
                        .map_err(QueryError::from)
                });
            let mut out = Vec::new();
            match found {
                Ok(Some(location)) => super::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    location,
                    |location, id| {
                        let reply = definition_location(request, &service, &uris, location)?;
                        super::prepare_reply(request, id, &reply)
                    },
                )
                .unwrap(),
                Ok(None) => super::publish_reply(&mut out, request, Some(json!(7)), ()).unwrap(),
                Err(error) => {
                    super::publish_query_failed(&mut out, request, Some(json!(7)), error).unwrap()
                }
            }
            out
        });

        let completion_file = "untitled:projected-completion-owners";
        let mut completion_service = crate::queries::Service::new();
        completion_service
            .open_buffer(completion_file, HALF.to_string())
            .unwrap();
        let completion_position = LspPosition {
            path: completion_file.to_string(),
            line: 11,
            character: 21,
        };
        assert_boundary(|request| {
            let owners = super::fitting(request, &completion_service, &completion_position)
                .and_then(|ranked| {
                    let symbols =
                        selected_position(request, &completion_service, &completion_position)
                            .and_then(|(session, offset)| {
                                session
                                    .symbols_with_request(
                                        request,
                                        &completion_position.path,
                                        offset,
                                    )
                                    .map_err(QueryError::from)
                            });
                    match symbols {
                        Ok(symbols) => Ok(super::CompletionOwners { symbols, ranked }),
                        Err(error) => ranked
                            .retire_with_request(request)
                            .map_err(QueryError::from)
                            .and(Err(error)),
                    }
                });
            let mut out = Vec::new();
            match owners {
                Ok(owners) => super::publish_temporary_reply(
                    &mut out,
                    request,
                    Some(json!(7)),
                    owners,
                    |owners, id| {
                        let items = completion_items(
                            request,
                            &owners.symbols,
                            &owners.ranked,
                            ClientCapabilities::default(),
                        )?;
                        super::prepare_reply(
                            request,
                            id,
                            &super::CompletionReply {
                                is_incomplete: false,
                                items: &items,
                            },
                        )
                    },
                )
                .unwrap(),
                Err(error) => {
                    super::publish_query_request_failed(&mut out, request, Some(json!(7)), error)
                        .unwrap()
                }
            }
            out
        });

        let request = CompilerRequest::new(CompilerProfile::default());
        let location = selected_position(&request, &service, &position)
            .and_then(|(session, offset)| {
                session
                    .definition_with_request(&request, &position.path, offset)
                    .map_err(QueryError::from)
            })
            .unwrap()
            .expect("the call has a definition");
        let mut out = Vec::new();
        super::publish_temporary_reply(
            &mut out,
            &request,
            Some(json!(7)),
            location,
            |location, id| {
                let empty = crate::queries::Service::new();
                let reply = definition_location(&request, &empty, &HashMap::new(), location)?;
                super::prepare_reply(&request, id, &reply)
            },
        )
        .unwrap();
        assert_eq!(reply(&unframe(&out), 7)["error"]["code"], -32803);
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn code_action_owners_have_exact_and_abnormal_boundaries() {
        let file = "untitled:owned-code-action";
        let mut service = crate::queries::Service::new();
        service.open_buffer(file, BROKEN.to_string()).unwrap();
        let uris = HashMap::from([(super::version_key(file), file.to_string())]);
        let params = json!({
            "textDocument": { "uri": file },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 0 },
            },
            "context": { "diagnostics": [] },
        });
        let run = |request: &CompilerRequest, params: &Value| {
            let mut out = Vec::new();
            match super::code_actions(request, &service, &uris, params) {
                Ok(actions) => {
                    super::publish_reply(&mut out, request, Some(json!(2)), &actions).unwrap()
                }
                Err(error) => {
                    super::publish_query_failed(&mut out, request, Some(json!(2)), error).unwrap()
                }
            }
            out
        };

        let baseline = CompilerRequest::new(CompilerProfile::default());
        let expected = run(&baseline, &params);
        let usage = baseline.usage();
        assert!(
            !reply(&unframe(&expected), 2)["result"]
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert_eq!(baseline.try_publish(), Err(CompilerError::Invalidated));

        let exact = CompilerRequest::new(request_profile(usage.work, usage.storage));
        assert_eq!(run(&exact, &params), expected);
        assert_eq!(exact.usage(), usage);
        assert_eq!(exact.try_publish(), Err(CompilerError::Invalidated));

        for (work, storage) in [
            (usage.work - 1, CompilerLimits::V1.storage),
            (CompilerLimits::V1.work, usage.storage - 1),
        ] {
            let request = CompilerRequest::new(request_profile(work, storage));
            let out = unframe(&run(&request, &params));
            assert!(reply(&out, 2)["error"].is_object());
            assert!(matches!(
                request.try_publish(),
                Err(CompilerError::BudgetExceeded { .. })
            ));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        let out = unframe(&run(&cancelled, &params));
        assert_eq!(reply(&out, 2)["error"]["code"], -32800);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let invalid = json!({
            "textDocument": { "uri": file },
            "range": {
                "start": { "line": 0, "character": 0 },
                "end": { "line": 0, "character": 0 },
            },
            "context": { "diagnostics": "invalid" },
        });
        let request = CompilerRequest::new(CompilerProfile::default());
        let out = unframe(&run(&request, &invalid));
        assert_eq!(reply(&out, 2)["error"]["code"], -32602);
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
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
    fn uri_and_document_owners_have_exact_and_abnormal_boundaries() {
        assert_owned_text_request_boundary(|request| {
            super::percent_decode_with_request(request, "a%20b")
        });
        assert_owned_text_request_boundary(|request| {
            super::percent_decode_path_with_request(request, "/a%20b/c.wzi")
        });
        assert_owned_text_request_boundary(|request| {
            super::percent_encode_with_request(request, "a b.wzi")
        });
        assert_owned_text_request_boundary(|request| {
            super::from_uri_with_request(request, "file:///a%20b.wzi")
        });
        assert_owned_text_request_boundary(|request| {
            super::to_uri_with_request(request, "a b.wzi")
        });

        let file = "untitled:owned-uri";
        let key = super::version_key(file);
        let uris = HashMap::from([(key, file.to_string())]);
        assert_owned_text_request_boundary(|request| {
            super::uri_for_with_request(request, file, &uris)
        });

        let document = json!({ "textDocument": { "uri": "file:///a%20b.wzi" } });
        assert_owned_text_request_boundary(|request| {
            super::document_with_request(request, &document).map(|(_, path)| path)
        });
        let position = json!({
            "textDocument": { "uri": "file:///a%20b.wzi" },
            "position": { "line": 2, "character": 3 },
        });
        assert_owned_text_request_boundary(|request| {
            super::lsp_position(request, &position).map(|position| position.path)
        });

        for invalid in ["good%2", "good%XZ"] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let error = super::percent_decode_with_request(&request, invalid).unwrap_err();
            assert!(matches!(&error, QueryError::Request(_)));
            crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
            request.try_publish().unwrap();
        }
        let request = CompilerRequest::new(CompilerProfile::default());
        let error =
            super::percent_decode_path_with_request(&request, "/good/a%2Fb.wzi").unwrap_err();
        assert!(matches!(&error, QueryError::Request(_)));
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();

        let invalid_position = json!({
            "textDocument": { "uri": "file:///a%20b.wzi" },
            "position": { "line": "two", "character": 3 },
        });
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = match super::lsp_position(&request, &invalid_position) {
            Ok(_) => panic!("an invalid LSP position must be rejected"),
            Err(error) => error,
        };
        assert!(matches!(&error, QueryError::Request(_)));
        crate::queries::prepare_query_error(&request, error, |_| Ok(())).unwrap();
        request.try_publish().unwrap();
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
