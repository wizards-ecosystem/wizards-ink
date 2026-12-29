use std::borrow::Cow;
use std::fmt;

use serde_json::Value;
use wizc::admission::charge_lookup;
use wizc::api::{CallableFacts, Hover};
use wizc::compiler_control::CompilerRequest;
use wizc::service::{QueryError, request_error};
use wizir::span::At;

use super::metering::{json_field_with_request, json_path_with_request};

#[derive(Clone, Copy, serde::Serialize)]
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

#[derive(Clone, Copy, serde::Serialize)]
pub(super) struct Range {
    end: Position,
    start: Position,
}

impl Range {
    pub(crate) fn from_points(start: At, end: At) -> Self {
        Self {
            end: end.into(),
            start: start.into(),
        }
    }
}

#[derive(serde::Serialize)]
pub(super) struct TextEdit<'new_text> {
    #[serde(rename = "newText")]
    pub(super) new_text: Cow<'new_text, str>,
    pub(super) range: Range,
}

#[derive(serde::Serialize)]
pub(super) struct HoverReply<'contents> {
    pub(super) contents: MarkupContent<'contents>,
}

#[derive(serde::Serialize)]
pub(super) struct MarkupContent<'value> {
    pub(super) kind: &'static str,
    pub(super) value: HoverText<'value>,
}

pub(super) struct HoverText<'hover>(pub(super) &'hover Hover);

impl fmt::Display for HoverText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.0.what)?;
        if let Some(ty) = self.0.ty.as_deref().filter(|ty| !ty.is_empty()) {
            write!(formatter, ": {ty}")?;
        }
        if let Some(facts) = &self.0.callable {
            write!(
                formatter,
                "\n\n{}",
                CallableText {
                    facts,
                    required: None
                }
            )?;
        }
        if !self.0.docs.is_empty() {
            write!(formatter, "\n\n---\n\n{}", self.0.docs)?;
        }
        Ok(())
    }
}

impl serde::Serialize for HoverText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

pub(super) struct CallableText<'facts> {
    pub(super) facts: &'facts CallableFacts,
    pub(super) required: Option<&'facts [String]>,
}

impl fmt::Display for CallableText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let facts = self.facts;
        if let Some(row) = &facts.row {
            write!(formatter, "Function type: {row}.\n\n")?;
        }
        if facts.unknown {
            formatter.write_str("Callable facts incomplete; inferred authority and behavior are known lower bounds.\n\n")?;
        }
        if let Some(required) = self.required {
            text_row(formatter, "Required for admission", required)?;
            formatter.write_str("\n\n")?;
        }
        text_row(formatter, "Inferred authority", &facts.inferred)?;
        formatter.write_str("\n\nDeclared ceiling: ")?;
        if let Some(declared) = &facts.declared {
            text_row(formatter, "uses", declared)?;
        } else {
            formatter.write_str(if facts.unknown {
                "unknown"
            } else {
                "not declared"
            })?;
        }
        formatter.write_str("\n\n")?;
        text_row(formatter, "Reserved headroom", &facts.reserved)?;
        formatter.write_str("\n\n")?;
        text_row(formatter, "Behavior", &facts.behavior)?;
        if !facts.origins.is_empty() {
            formatter.write_str("\n\nCapture origins:")?;
            for origin in &facts.origins {
                write!(
                    formatter,
                    "\n{}: {} ({})",
                    origin.module, origin.effect, origin.provenance
                )?;
            }
        }
        if !facts.sources.is_empty() {
            formatter.write_str("\n\nSources:")?;
            for source in &facts.sources {
                write!(formatter, "\n{}: {source}", source.entering)?;
            }
        }
        if !facts.forwards.is_empty() {
            formatter.write_str("\n\n")?;
            text_row(formatter, "Forwards", &facts.forwards)?;
        }
        if !facts.cleanup_forwards.is_empty() {
            formatter.write_str("\n\n")?;
            text_row(formatter, "Cleanup forwards", &facts.cleanup_forwards)?;
        }
        if !facts.evidence.is_empty() {
            formatter.write_str("\n\nEvidence:")?;
            for fact in &facts.evidence {
                write!(formatter, "\n{} ({})", fact.class, fact.via)?;
            }
        }
        formatter.write_str("\n\n")?;
        formatter.write_str(wizc::service::SUSPENSION_NOTE)
    }
}

impl serde::Serialize for CallableText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(serde::Serialize)]
pub(super) struct CallableDocumentation<'value> {
    pub(super) kind: &'static str,
    pub(super) value: CallableText<'value>,
}

#[derive(serde::Serialize)]
pub(super) struct DefinitionReply {
    pub(super) range: Range,
    pub(super) uri: String,
}

#[derive(serde::Serialize)]
pub(super) struct CompletionReply<'items> {
    #[serde(rename = "isIncomplete")]
    pub(super) incomplete: bool,
    pub(super) items: &'items [CompletionItem<'items>],
    /// Wizzy's answer for the text before the cursor, for a client that asked.
    #[serde(rename = "prefixTypability", skip_serializing_if = "Option::is_none")]
    pub(super) prefix_typability: Option<&'items wizc::api::PrefixTypability>,
}

#[derive(serde::Serialize)]
pub(super) struct CompletionItem<'symbols> {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) detail: Option<&'symbols str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) documentation: Option<CallableDocumentation<'symbols>>,
    pub(super) kind: u32,
    pub(super) label: &'symbols str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) preselect: Option<bool>,
    #[serde(rename = "sortText")]
    pub(super) sort_text: SortText<'symbols>,
}

pub(super) struct SortText<'name> {
    pub(super) name: &'name str,
    pub(super) rank: usize,
}

impl fmt::Display for SortText<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{:03}{}", self.rank, self.name)
    }
}

impl serde::Serialize for SortText<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(serde::Serialize)]
pub(super) struct CodeActionDiagnostic {
    pub(super) code: &'static str,
    pub(super) message: String,
    pub(super) range: Range,
}

#[derive(serde::Serialize)]
pub(super) struct CodeActionEdit {
    pub(super) changes: OneFileChanges,
}

pub(super) struct OneFileChanges {
    pub(super) edits: Vec<TextEdit<'static>>,
    pub(super) uri: String,
}

impl serde::Serialize for OneFileChanges {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(1))?;
        map.serialize_entry(&self.uri, &self.edits)?;
        map.end()
    }
}

#[derive(serde::Serialize)]
pub(super) struct CodeAction {
    pub(super) diagnostics: [CodeActionDiagnostic; 1],
    pub(super) edit: CodeActionEdit,
    pub(super) kind: &'static str,
    pub(super) title: String,
}

#[derive(serde::Serialize)]
pub(super) struct VersionedTextDocument {
    pub(super) uri: String,
    pub(super) version: Option<i64>,
}

#[derive(serde::Serialize)]
pub(super) struct TextDocumentEdit<'edits> {
    pub(super) edits: Vec<TextEdit<'edits>>,
    #[serde(rename = "textDocument")]
    pub(super) text_document: VersionedTextDocument,
}

#[derive(serde::Serialize)]
pub(super) struct RenameFile {
    pub(super) kind: &'static str,
    #[serde(rename = "newUri")]
    pub(super) new_uri: String,
    #[serde(rename = "oldUri")]
    pub(super) old_uri: String,
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum DocumentEdit<'edits> {
    Text(TextDocumentEdit<'edits>),
    Rename(RenameFile),
}

#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum WorkspaceEdit<'document_changes> {
    DocumentChanges {
        #[serde(rename = "documentChanges")]
        document_changes: Vec<DocumentEdit<'document_changes>>,
    },
    Changes {
        changes: WorkspaceChanges<'document_changes>,
    },
}

#[derive(Default)]
pub(super) struct WorkspaceChanges<'entries> {
    pub(super) entries: Vec<WorkspaceChangeEntry<'entries>>,
}

impl serde::Serialize for WorkspaceChanges<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;

        let mut map = serializer.serialize_map(Some(self.entries.len()))?;
        for entry in &self.entries {
            map.serialize_entry(&entry.uri, &entry.edits)?;
        }
        map.end()
    }
}

pub(super) struct WorkspaceChangeEntry<'edits> {
    pub(super) edits: Vec<TextEdit<'edits>>,
    pub(super) uri: String,
}

#[derive(serde::Serialize)]
pub(super) struct DiagnosticPublication<'diagnostics> {
    pub(super) diagnostics: Vec<LspDiagnostic<'diagnostics>>,
    pub(super) uri: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) version: Option<i64>,
}

#[derive(serde::Serialize)]
pub(super) struct LspDiagnostic<'diagnostic> {
    pub(super) code: &'diagnostic str,
    pub(super) message: &'diagnostic str,
    pub(super) range: Range,
    pub(super) severity: u8,
    pub(super) source: &'static str,
}

#[derive(serde::Serialize)]
pub(super) struct InitializeResult {
    capabilities: ServerCapabilities,
    #[serde(rename = "serverInfo")]
    server_info: ServerInfo,
}

#[derive(serde::Serialize)]
struct ServerCapabilities {
    #[serde(rename = "codeActionProvider")]
    code_action_provider: CodeActionProvider,
    #[serde(rename = "completionProvider")]
    completion_provider: CompletionOptions,
    #[serde(rename = "definitionProvider")]
    definition_provider: bool,
    #[serde(rename = "referencesProvider")]
    references_provider: bool,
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

#[derive(serde::Serialize)]
#[serde(untagged)]
enum CodeActionProvider {
    Disabled(bool),
    Options(CodeActionOptions),
}

#[derive(serde::Serialize)]
struct CodeActionOptions {
    #[serde(rename = "codeActionKinds")]
    code_action_kinds: [&'static str; 1],
}

#[derive(serde::Serialize)]
struct CompletionOptions {
    #[serde(rename = "triggerCharacters")]
    trigger_characters: [&'static str; 1],
}

#[derive(serde::Serialize)]
struct TextDocumentSync {
    change: u8,
    #[serde(rename = "openClose")]
    open_close: bool,
    save: bool,
}

#[derive(serde::Serialize)]
struct ServerInfo {
    name: &'static str,
    version: &'static str,
}

#[derive(Clone, Copy)]
pub(super) struct ClientCapabilities {
    pub(super) document_changes: bool,
    pub(super) rename_files: bool,
    pub(super) code_action_literals: bool,
    pub(super) completion_preselect: bool,
    pub(super) completion_kind_mask: u32,
    pub(super) prefix_typability: bool,
}

impl ClientCapabilities {
    pub(crate) fn from_initialize_with_request(
        request: &CompilerRequest,
        params: &Value,
    ) -> Result<Self, QueryError> {
        request.work(1)?;
        if let Some(capabilities) = json_field_with_request(request, params, "capabilities")?
            && !capabilities.is_object()
        {
            return Err(request_error(
                request,
                format_args!("capabilities must be an object"),
            ));
        }
        require_utf16_positions(request, params)?;
        let document_changes = optional_boolean(
            request,
            params,
            &[
                "capabilities",
                "workspace",
                "workspaceEdit",
                "documentChanges",
            ],
            format_args!("workspaceEdit.documentChanges must be boolean"),
        )?;
        let rename_files = supports_file_renames(request, params)?;
        let code_action_literals = supports_code_action_literals(request, params)?;
        let completion_preselect = optional_boolean(
            request,
            params,
            &[
                "capabilities",
                "textDocument",
                "completion",
                "completionItem",
                "preselectSupport",
            ],
            format_args!("completionItem.preselectSupport must be boolean"),
        )?;
        let completion_kind_mask = completion_kind_mask(request, params)?;
        let prefix_typability = optional_boolean(
            request,
            params,
            &["capabilities", "experimental", "wizzyPrefixTypability"],
            format_args!("experimental.wizzyPrefixTypability must be boolean"),
        )?;
        Ok(Self {
            document_changes,
            rename_files: document_changes && rename_files,
            code_action_literals,
            completion_preselect,
            completion_kind_mask,
            prefix_typability,
        })
    }

    pub(crate) fn supports_completion_kind(self, kind: u32) -> bool {
        self.completion_kind_mask & (1_u32 << kind) != 0
    }
}

impl Default for ClientCapabilities {
    fn default() -> Self {
        Self {
            document_changes: false,
            rename_files: false,
            code_action_literals: false,
            completion_preselect: false,
            completion_kind_mask: (1_u32 << 19) - 2,
            prefix_typability: false,
        }
    }
}

#[derive(serde::Serialize)]
pub(super) struct EmptyDiagnostics<'diagnostics> {
    pub(super) diagnostics: &'diagnostics [()],
    pub(super) uri: &'diagnostics str,
}

pub(super) fn initialize_result(capabilities: ClientCapabilities) -> InitializeResult {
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
            references_provider: true,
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

fn completion_kind_mask(request: &CompilerRequest, params: &Value) -> Result<u32, QueryError> {
    let Some(value) = json_path_with_request(
        request,
        params,
        &[
            "capabilities",
            "textDocument",
            "completion",
            "completionItemKind",
            "valueSet",
        ],
    )?
    else {
        return Ok(ClientCapabilities::default().completion_kind_mask);
    };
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
            .filter(|kind| i32::try_from(*kind).is_ok())
            .ok_or_else(|| {
                request_error(
                    request,
                    format_args!("completionItemKind.valueSet must contain LSP unsigned integers"),
                )
            })?;
        if (1..=25).contains(&kind) {
            mask |= 1_u32 << kind;
        }
    }
    Ok(mask)
}

fn text_row(formatter: &mut fmt::Formatter<'_>, label: &str, values: &[String]) -> fmt::Result {
    write!(formatter, "{label}: ")?;
    if let Some((first, rest)) = values.split_first() {
        formatter.write_str(first)?;
        for value in rest {
            write!(formatter, ", {value}")?;
        }
        Ok(())
    } else {
        formatter.write_str("none")
    }
}

fn require_utf16_positions(request: &CompilerRequest, params: &Value) -> Result<(), QueryError> {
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
            charge_lookup(request, encoding.len())?;
            utf16 |= encoding == "utf-16";
        }
        if !utf16 {
            return Err(request_error(
                request,
                format_args!("the client must support UTF-16 positions"),
            ));
        }
    }
    Ok(())
}

fn optional_boolean(
    request: &CompilerRequest,
    params: &Value,
    path: &[&str],
    must_be_boolean: fmt::Arguments<'_>,
) -> Result<bool, QueryError> {
    match json_path_with_request(request, params, path)? {
        Some(value) => value
            .as_bool()
            .ok_or_else(|| request_error(request, must_be_boolean)),
        None => Ok(false),
    }
}

fn supports_file_renames(request: &CompilerRequest, params: &Value) -> Result<bool, QueryError> {
    let Some(value) = json_path_with_request(
        request,
        params,
        &[
            "capabilities",
            "workspace",
            "workspaceEdit",
            "resourceOperations",
        ],
    )?
    else {
        return Ok(false);
    };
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
        charge_lookup(request, operation.len())?;
        rename |= operation == "rename";
    }
    Ok(rename)
}

fn supports_code_action_literals(
    request: &CompilerRequest,
    params: &Value,
) -> Result<bool, QueryError> {
    let Some(value) = json_path_with_request(
        request,
        params,
        &["capabilities", "textDocument", "codeAction"],
    )?
    else {
        return Ok(false);
    };
    let code_action = value.as_object().ok_or_else(|| {
        request_error(
            request,
            format_args!("textDocument.codeAction must be an object"),
        )
    })?;
    charge_lookup(request, "codeActionLiteralSupport".len())?;
    let Some(support) = code_action.get("codeActionLiteralSupport") else {
        return Ok(false);
    };
    validate_code_action_literal_support(request, support)?;
    Ok(true)
}

fn validate_code_action_literal_support(
    request: &CompilerRequest,
    support: &Value,
) -> Result<(), QueryError> {
    let support = support.as_object().ok_or_else(|| {
        request_error(
            request,
            format_args!("codeActionLiteralSupport must be an object"),
        )
    })?;
    request.work(1)?;
    charge_lookup(request, "codeActionKind".len())?;
    let kind = support
        .get("codeActionKind")
        .and_then(Value::as_object)
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("codeActionLiteralSupport.codeActionKind.valueSet must be an array"),
            )
        })?;
    charge_lookup(request, "valueSet".len())?;
    let kinds = kind
        .get("valueSet")
        .and_then(Value::as_array)
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("codeActionLiteralSupport.codeActionKind.valueSet must be an array"),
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
    Ok(())
}
