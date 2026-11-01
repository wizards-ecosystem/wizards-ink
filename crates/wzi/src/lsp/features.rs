use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

use serde_json::Value;
use wizc::api::{
    FileDiagnostic, FileRename, Fit, Location, PrefixTypability, RetireWithRequest, Session,
    SourcePositions, Symbol, SymbolKind, WorkspaceChange, WorkspaceEdits,
};
use wizc::compiler_control::{CompilerError, CompilerRequest};
use wizc::diagnostics::FixIt;
use wizc::span::Span;

use crate::compiler::{
    admit_scalar_collection_owner, admit_scalar_owner, charge_collection_retirement_walk,
    charge_lookup, charge_owned_text_retirement_walk, checked_capacity, checked_sum, request_size,
};
use crate::queries::{QueryError, Service, request_error};

use super::identity::{
    document_with_request, to_uri_with_request, uri_for_with_request, version_key_with_request,
};
use super::metering::{
    admit_temporary_lsp_collection, admit_temporary_lsp_scalar, checked_product,
};
use super::protocol::{
    CallableDocumentation, CallableText, ClientCapabilities, CodeAction, CodeActionDiagnostic,
    CodeActionEdit, CompletionItem, DefinitionReply, DocumentEdit, OneFileChanges, Range,
    RenameFile, SortText, TextDocumentEdit, TextEdit, VersionedTextDocument, WorkspaceChangeEntry,
    WorkspaceChanges, WorkspaceEdit,
};

const LSP_UINTEGER_MAX: u64 = i32::MAX as u64;

pub(super) struct CompletionOwners {
    pub(super) symbols: Vec<Symbol>,
    pub(super) ranked: Vec<Fit>,
    pub(super) prefix: Option<PrefixTypability>,
}

impl RetireWithRequest for CompletionOwners {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        let Self {
            symbols,
            ranked,
            prefix,
        } = self;
        symbols.retire_with_request(request)?;
        ranked.retire_with_request(request)?;
        prefix.retire_with_request(request)
    }
}

pub(super) enum FormattedDocument {
    Text(String),
    Diagnostics(Vec<wizc::diagnostics::Diagnostic>),
    Missing,
}

pub(super) struct LspPosition {
    pub(super) path: String,
    pub(super) line: u32,
    pub(super) character: u32,
}

#[derive(Default)]
struct WorkspaceEditOutput<'change> {
    changes: WorkspaceChanges<'change>,
    changes_capacity: u64,
    changes_key_bytes: u64,
    document_changes: Vec<DocumentEdit<'change>>,
    document_changes_capacity: u64,
}

impl<'change> WorkspaceEditOutput<'change> {
    fn push_file_edits(
        &mut self,
        request: &CompilerRequest,
        capabilities: ClientCapabilities,
        edits: Vec<TextEdit<'change>>,
        uri: String,
        version: Option<i64>,
    ) -> Result<(), QueryError> {
        if capabilities.document_changes {
            admit_temporary_lsp_scalar(request)?;
            request.nodes(3)?;
            request.push_vec(
                &mut self.document_changes,
                &mut self.document_changes_capacity,
                DocumentEdit::Text(TextDocumentEdit {
                    edits,
                    text_document: VersionedTextDocument { uri, version },
                }),
            )?;
        } else {
            charge_lookup(request, uri.len())?;
            request.nodes(1)?;
            self.changes_key_bytes = checked_sum(
                request,
                self.changes_key_bytes,
                request_size(request, uri.len())?,
            )?;
            admit_temporary_lsp_scalar(request)?;
            request.push_vec(
                &mut self.changes.entries,
                &mut self.changes_capacity,
                WorkspaceChangeEntry { edits, uri },
            )?;
        }
        Ok(())
    }

    fn push_file_rename(
        &mut self,
        request: &CompilerRequest,
        service: &Service,
        document_uris: &HashMap<String, String>,
        rename: &FileRename,
    ) -> Result<(), QueryError> {
        let revision = rename.revision;
        let old_file = rename.old_file.as_str();
        let new_file = rename.new_file.as_str();
        let (_, current_revision) = session_at_revision(
            request,
            service,
            old_file,
            format_args!("file rename refers to unknown file `{old_file}`"),
        )?;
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
            &mut self.document_changes,
            &mut self.document_changes_capacity,
            DocumentEdit::Rename(RenameFile {
                kind: "rename",
                new_uri,
                old_uri,
            }),
        )?;
        Ok(())
    }

    fn into_edit(
        mut self,
        request: &CompilerRequest,
        capabilities: ClientCapabilities,
    ) -> Result<WorkspaceEdit<'change>, QueryError> {
        if capabilities.document_changes {
            Ok(WorkspaceEdit::DocumentChanges {
                document_changes: self.document_changes,
            })
        } else {
            request.sort(
                request_size(request, self.changes.entries.len())?,
                self.changes_key_bytes,
            )?;
            self.changes
                .entries
                .sort_unstable_by(|left, right| left.uri.cmp(&right.uri));
            Ok(WorkspaceEdit::Changes {
                changes: self.changes,
            })
        }
    }
}

pub(super) fn definition_location(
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

pub(super) fn completion_items<'symbols>(
    request: &CompilerRequest,
    symbols: &'symbols [Symbol],
    ranked: &[Fit],
    capabilities: ClientCapabilities,
) -> Result<Vec<CompletionItem<'symbols>>, QueryError> {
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
        charge_lookup(request, name.len())?;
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
        charge_lookup(request, name.len())?;
        let rank = ranks.get(name).copied();
        admit_temporary_lsp_scalar(request)?;
        request.nodes(1)?;
        request.push_vec(
            &mut items,
            &mut capacity,
            CompletionItem {
                detail: symbol.ty.as_deref(),
                documentation: symbol.callable.as_ref().map(|facts| CallableDocumentation {
                    kind: "markdown",
                    value: CallableText {
                        facts,
                        required: Some(&symbol.required),
                    },
                }),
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
    charge_collection_retirement_walk(request, ranks.len())?;
    Ok(items)
}

/// Every machine-applicable fix on a diagnostic overlapping the requested range.
pub(super) fn code_actions(
    request: &CompilerRequest,
    service: &Service,
    document_uris: &HashMap<String, String>,
    params: &Value,
) -> Result<Vec<CodeAction>, QueryError> {
    request.work(1)?;
    let (_, path) = document_with_request(request, params)?;
    if !context_accepts_quickfix(request, params)? {
        return Ok(Vec::new());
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
        let (start, end) = requested_offsets(request, params, &positions, session, &path)?;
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
                    let edits = fix_text_edits(request, &positions, fix)?;
                    let required = checked_capacity(request, actions.len(), 1)?;
                    request.reserve_vec(&mut actions, &mut actions_capacity, required)?;
                    let action = fix_code_action(
                        request,
                        &positions,
                        &path,
                        document_uris,
                        entry,
                        fix,
                        edits,
                    )?;
                    request.push_vec(&mut actions, &mut actions_capacity, action)?;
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

pub(super) fn nameable_completion_owners(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<CompletionOwners, QueryError> {
    let ranked = fitting(request, service, position)?;
    let symbols = selected_position(request, service, position).and_then(|(session, offset)| {
        session
            .symbols_with_request(request, &position.path, offset)
            .map_err(QueryError::from)
    });
    let symbols = match symbols {
        Ok(symbols) => symbols,
        Err(error) => {
            return ranked
                .retire_with_request(request)
                .map_err(QueryError::from)
                .and(Err(error));
        }
    };
    Ok(CompletionOwners {
        symbols,
        ranked,
        prefix: None,
    })
}

pub(super) fn formatted_document(
    request: &CompilerRequest,
    service: &Service,
    path: &str,
) -> Result<FormattedDocument, QueryError> {
    service
        .for_file_with_request(request, path)
        .and_then(|session| match session.format_with_request(request, path) {
            Ok(Some(text)) => Ok(FormattedDocument::Text(text)),
            Ok(None) => Ok(FormattedDocument::Missing),
            Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                Ok(FormattedDocument::Diagnostics(diagnostics))
            }
            Err(wizc::fmt::FormatError::Compiler(error)) => Err(QueryError::Compiler(error)),
        })
}

pub(super) fn formatted_edit<'text>(
    request: &CompilerRequest,
    service: &Service,
    path: &str,
    text: &'text str,
) -> Result<TextEdit<'text>, QueryError> {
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

/// The names that would fit at a position, best first.
pub(super) fn fitting(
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

/// Whether the text before the cursor can still extend to a well-typed program.
pub(super) fn prefix_at(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<Option<PrefixTypability>, QueryError> {
    let (session, offset) = selected_position(request, service, position)?;
    let Some(revision) = session.revision_with_request(request, &position.path)? else {
        return Ok(None);
    };
    Ok(session.prefix_typability_with_request(request, &position.path, offset, revision)?)
}

pub(super) fn member_context(
    request: &CompilerRequest,
    service: &Service,
    position: &LspPosition,
) -> Result<Option<Vec<Symbol>>, QueryError> {
    let (session, offset) = selected_position(request, service, position)?;
    session
        .member_context_with_request(request, &position.path, offset)
        .map_err(QueryError::from)
}

pub(super) fn rename_at(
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

pub(super) fn lsp_position(
    request: &CompilerRequest,
    params: &Value,
) -> Result<LspPosition, QueryError> {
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

pub(super) fn selected_position<'service>(
    request: &CompilerRequest,
    service: &'service Service,
    position: &LspPosition,
) -> Result<(&'service Session, u32), QueryError> {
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
    let offset = clamped_offset(
        request,
        &positions,
        session,
        &position.path,
        position.line,
        position.character,
    )?;
    positions.retire_with_request(request)?;
    let offset = offset.ok_or_else(|| {
        request_error(
            request,
            format_args!("position is outside the document or inside a UTF-16 surrogate pair"),
        )
    })?;
    Ok((session, offset))
}

pub(super) fn workspace_edit<'change>(
    request: &CompilerRequest,
    service: &Service,
    versions: &HashMap<String, i64>,
    document_uris: &HashMap<String, String>,
    capabilities: ClientCapabilities,
    change: &'change WorkspaceChange,
) -> Result<WorkspaceEdit<'change>, QueryError> {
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
    let mut output = WorkspaceEditOutput::default();
    if !change.edits.is_empty() {
        admit_temporary_lsp_collection(request)?;
    }
    let mut seen_edit_files = HashSet::new();
    let mut seen_edit_files_capacity = 0;
    for file_edits in &change.edits {
        request.work(1)?;
        let file = file_edits.file.as_str();
        let key = version_key_with_request(request, file)?;
        if !reserve_first_sighting(
            request,
            &mut seen_edit_files,
            &mut seen_edit_files_capacity,
            &key,
        )? {
            return Err(request_error(
                request,
                format_args!("rename query returned more than one edit group for `{file}`"),
            ));
        }
        let edits = checked_group_edits(request, service, file_edits)?;
        charge_lookup(request, key.len())?;
        let version = versions.get(&key).copied();
        let uri = uri_for_with_request(request, file, document_uris)?;
        charge_owned_text_retirement_walk(request, &uri)?;
        seen_edit_files.insert(key);
        output.push_file_edits(request, capabilities, edits, uri, version)?;
    }
    if !change.renames.is_empty() {
        admit_temporary_lsp_collection(request)?;
    }
    let mut seen_renames = HashSet::new();
    let mut seen_renames_capacity = 0;
    for rename in &change.renames {
        request.work(1)?;
        let old_file = rename.old_file.as_str();
        let key = version_key_with_request(request, old_file)?;
        if !reserve_first_sighting(request, &mut seen_renames, &mut seen_renames_capacity, &key)? {
            return Err(request_error(
                request,
                format_args!("rename query returned more than one file operation for `{old_file}`"),
            ));
        }
        seen_renames.insert(key);
        output.push_file_rename(request, service, document_uris, rename)?;
    }
    request.nodes(1)?;
    output.into_edit(request, capabilities)
}

pub(super) fn contextualize_request_error(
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

fn session_at_revision<'service>(
    request: &CompilerRequest,
    service: &'service Service,
    file: &str,
    unknown_file: fmt::Arguments<'_>,
) -> Result<(&'service Session, u64), QueryError> {
    let session = service
        .for_file_with_request(request, file)
        .map_err(|error| contextualize_request_error(request, error, unknown_file))?;
    let current_revision = session
        .revision_with_request(request, file)?
        .ok_or_else(|| request_error(request, unknown_file))?;
    Ok((session, current_revision))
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

fn context_accepts_quickfix(request: &CompilerRequest, params: &Value) -> Result<bool, QueryError> {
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
    let Some(only) = context.get("only") else {
        return Ok(true);
    };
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
    Ok(accepts_quickfix)
}

// LSP: a character past the line end is the line length, and the length excludes the line break.
fn clamped_offset(
    request: &CompilerRequest,
    positions: &SourcePositions<'_>,
    session: &Session,
    path: &str,
    line: u32,
    character: u32,
) -> Result<Option<u32>, QueryError> {
    if let Some(offset) = positions.utf16_offset(line, character)? {
        // An unmetered read: a position this does not move keeps its exact bill.
        let inside_terminator = session.source(path)?.is_some_and(|source| {
            let bytes = source.as_bytes();
            let at = offset as usize;
            at > 0 && bytes.get(at) == Some(&b'\n') && bytes[at - 1] == b'\r'
        });
        return Ok(Some(offset - u32::from(inside_terminator)));
    }
    let Some(start) = positions.utf16_offset(line, 0)? else {
        return Ok(None);
    };
    let rest = &open_source(request, session, path)?[start as usize..];
    let mut length = rest.len();
    for (index, byte) in rest.bytes().enumerate() {
        request.work(1)?;
        if byte == b'\n' {
            length = if rest[..index].ends_with('\r') {
                index - 1
            } else {
                index
            };
            break;
        }
    }
    let end = start + length as u32;
    let Some(line_end) = positions.utf16_at(end)? else {
        return Ok(None);
    };
    Ok((character > line_end.column).then_some(end))
}

fn open_source<'session>(
    request: &CompilerRequest,
    session: &'session Session,
    path: &str,
) -> Result<&'session str, QueryError> {
    session.source_with_request(request, path)?.ok_or_else(|| {
        request_error(
            request,
            format_args!("position refers to a file outside the selected session"),
        )
    })
}

fn requested_offsets(
    request: &CompilerRequest,
    params: &Value,
    positions: &SourcePositions<'_>,
    session: &Session,
    path: &str,
) -> Result<(u32, u32), QueryError> {
    let start_line = u32_at_with_request(request, params, "/range/start/line", "range.start.line")?;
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
    let start = clamped_offset(
        request,
        positions,
        session,
        path,
        start_line,
        start_character,
    )?
    .ok_or_else(|| {
        request_error(
            request,
            format_args!("range.start is outside the document or inside a UTF-16 surrogate pair"),
        )
    })?;
    let end = match clamped_offset(request, positions, session, path, end_line, end_character)? {
        Some(end) => Some(end),
        // LSP: a range holding a line's break ends at the next line's start, even past the last line.
        None if end_character == 0
            && end_line > 0
            && positions.utf16_offset(end_line - 1, 0)?.is_some() =>
        {
            Some(open_source(request, session, path)?.len() as u32)
        }
        None => None,
    }
    .ok_or_else(|| {
        request_error(
            request,
            format_args!("range.end is outside the document or inside a UTF-16 surrogate pair"),
        )
    })?;
    if start > end {
        return Err(request_error(
            request,
            format_args!("range start must not follow range end"),
        ));
    }
    Ok((start, end))
}

fn fix_text_edits(
    request: &CompilerRequest,
    positions: &SourcePositions<'_>,
    fix: &FixIt,
) -> Result<Vec<TextEdit<'static>>, QueryError> {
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
                new_text: Cow::Owned(request.copy_temporary_text(&edit.replacement)?),
                range: Range::from_points(start, end),
            },
        )?;
    }
    Ok(edits)
}

fn fix_code_action(
    request: &CompilerRequest,
    positions: &SourcePositions<'_>,
    path: &str,
    document_uris: &HashMap<String, String>,
    entry: &FileDiagnostic,
    fix: &FixIt,
    edits: Vec<TextEdit<'static>>,
) -> Result<CodeAction, QueryError> {
    let message = request.copy_temporary_text(&entry.diagnostic.message)?;
    let title = request.copy_temporary_text(&fix.message)?;
    let (diagnostic_start, diagnostic_end) = positions.utf16_span(entry.diagnostic.span)?;
    let uri = uri_for_with_request(request, path, document_uris)?;
    admit_temporary_lsp_scalar(request)?;
    request.nodes(4)?;
    Ok(CodeAction {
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
    })
}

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

fn u32_at_with_request(
    request: &CompilerRequest,
    params: &Value,
    pointer: &str,
    name: &str,
) -> Result<u32, QueryError> {
    request.work(checked_sum(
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
    if number > LSP_UINTEGER_MAX {
        return Err(request_error(
            request,
            format_args!("{name} is past the LSP uinteger maximum of {LSP_UINTEGER_MAX}"),
        ));
    }
    Ok(number as u32)
}

fn reserve_first_sighting(
    request: &CompilerRequest,
    seen: &mut HashSet<String>,
    seen_capacity: &mut u64,
    key: &str,
) -> Result<bool, QueryError> {
    charge_lookup(request, key.len())?;
    if seen.contains(key) {
        return Ok(false);
    }
    let required = checked_capacity(request, seen.len(), 1)?;
    request.reserve_set(seen, seen_capacity, required)?;
    admit_temporary_lsp_scalar(request)?;
    request.nodes(1)?;
    Ok(true)
}

fn checked_group_edits<'change>(
    request: &CompilerRequest,
    service: &Service,
    file_edits: &'change WorkspaceEdits,
) -> Result<Vec<TextEdit<'change>>, QueryError> {
    let revision = file_edits.revision;
    let file = file_edits.file.as_str();
    let unknown_file = format_args!("rename edit group refers to unknown file `{file}`");
    let (session, current_revision) = session_at_revision(request, service, file, unknown_file)?;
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
        .ok_or_else(|| request_error(request, unknown_file))?;
    let edits = (|| {
        let source_length = session
            .source_with_request(request, file)?
            .ok_or_else(|| request_error(request, unknown_file))?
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
                    format_args!("rename edit {edit_index} for `{file}` has a reversed byte span"),
                ));
            }
            if span.start as usize > source_length {
                return Err(request_error(
                    request,
                    format_args!("rename edit {edit_index} for `{file}` starts outside the source"),
                ));
            }
            if span.end as usize > source_length {
                return Err(request_error(
                    request,
                    format_args!("rename edit {edit_index} for `{file}` ends outside the source"),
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
        refuse_overlapping_spans(request, file, spans)?;
        Ok(edits)
    })();
    positions.retire_with_request(request)?;
    edits
}

fn refuse_overlapping_spans(
    request: &CompilerRequest,
    file: &str,
    mut spans: Vec<Span>,
) -> Result<(), QueryError> {
    let span_count = request_size(request, spans.len())?;
    let span_key_bytes = checked_product(request, span_count, 8)?;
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
    Ok(())
}
