use std::borrow::Cow;
use std::collections::{HashMap, HashSet};
use std::fmt;

use serde_json::Value;
use wizc::api::{
    Fit, Location, PrefixTypability, RetireWithRequest, Symbol, SymbolKind, WorkspaceChange,
};
use wizc::compiler_control::{CompilerError, CompilerRequest};

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};
use crate::queries::{QueryError, Service, request_error};

use super::identity::{
    document_with_request, to_uri_with_request, uri_for_with_request, version_key_with_request,
};
use super::metering::{
    admit_temporary_lsp_collection, admit_temporary_lsp_scalar,
    charge_lsp_collection_retirement_walk, charge_owned_text_retirement_walk, request_capacity,
    request_size, request_work_product, request_work_sum,
};
use super::protocol::{
    CallableDocumentation, CallableText, ClientCapabilities, CodeAction, CodeActionDiagnostic,
    CodeActionEdit, CompletionItem, DefinitionReply, DocumentEdit, OneFileChanges, Range,
    RenameFile, SortText, TextDocumentEdit, TextEdit, VersionedTextDocument, WorkspaceChangeEntry,
    WorkspaceChanges, WorkspaceEdit,
};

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
    charge_lsp_collection_retirement_walk(request, ranks.len())?;
    Ok(items)
}

/// Every machine-applicable fix on a diagnostic overlapping the request's
/// range, as a workspace edit the editor can apply.
pub(super) fn code_actions(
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

/// Runs a positional query, converting the editor's UTF-16 column first.
/// The names that would fit at a position, best first.
///
/// `fits` ranks by what already has the type and then by what would have it
/// after a call, and drops anything the enclosing `uses` clause would not
/// allow, so completion inherits all three for nothing.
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

/// Whether the document's text before the cursor can still extend to a
/// well-typed program, at the session's current revision.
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
) -> Result<Option<Vec<wizc::api::Symbol>>, QueryError> {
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
) -> Result<(&'service wizc::api::Session, u32), QueryError> {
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
