use std::collections::{HashMap, HashSet};
use std::io::Write;

use wizc::api::{FileDiagnostic, ProgramView, RetireWithRequest, SourcePositions};
use wizc::compiler_control::{CompilerError, CompilerRequest};
use wizc::diagnostics::Severity;

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner};
use crate::queries::{QueryError, Service, WorkspaceView, request_error};

use super::identity::{to_uri_with_request, version_key_with_request};
use super::metering::{
    admit_temporary_lsp_collection, admit_temporary_lsp_scalar,
    charge_lsp_collection_retirement_walk, charge_owned_text_retirement_walk, request_capacity,
    request_size, request_work_sum, retire_source_positions,
};
use super::protocol::{DiagnosticPublication, EmptyDiagnostics, LspDiagnostic, Range};
use super::transport::{
    Notification, prepare_json, publish_notification_failure, write_prepared_message,
};

type DiagnosticGroups<'diagnostics> = HashMap<String, (Vec<LspDiagnostic<'diagnostics>>, u64)>;

pub(super) enum DocumentChange<'file> {
    Open {
        file: &'file str,
        source: &'file str,
    },
    Close {
        file: &'file str,
    },
    Unchanged,
}

pub(super) struct PreparedDocuments {
    document_uris: HashMap<String, String>,
    versions: HashMap<String, i64>,
    published_uris: HashMap<String, String>,
    pub(super) bodies: Vec<String>,
}

impl PreparedDocuments {
    pub(super) fn commit(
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

#[derive(Clone, Copy)]
pub(super) struct DocumentState<'document_uris> {
    document_uris: &'document_uris HashMap<String, String>,
    versions: &'document_uris HashMap<String, i64>,
    published_uris: &'document_uris HashMap<String, String>,
}

impl<'document_uris> DocumentState<'document_uris> {
    pub(super) fn new(
        document_uris: &'document_uris HashMap<String, String>,
        versions: &'document_uris HashMap<String, i64>,
        published_uris: &'document_uris HashMap<String, String>,
    ) -> Self {
        Self {
            document_uris,
            versions,
            published_uris,
        }
    }
}

pub(super) struct StagedDocumentMaps {
    pub(super) document_uris: HashMap<String, String>,
    uri_capacity: u64,
    pub(super) versions: HashMap<String, i64>,
    version_capacity: u64,
    pub(super) precharged_entries: usize,
}

#[derive(Default)]
struct WorkspaceFiles {
    seen: HashSet<String>,
    seen_capacity: u64,
    files: Vec<String>,
    files_capacity: u64,
    owners_admitted: bool,
}

impl WorkspaceFiles {
    fn add_session(
        &mut self,
        request: &CompilerRequest,
        session: ProgramView<'_>,
    ) -> Result<(), QueryError> {
        request.work(1)?;
        let session_files = session.files_with_request(request)?;
        let collected = (|| {
            for path in &session_files {
                request.work(1)?;
                let key = version_key_with_request(request, path)?;
                request.lookup(request_size(request, key.len())?)?;
                if !self.seen.contains(&key) {
                    if !self.owners_admitted {
                        admit_temporary_lsp_collection(request)?;
                        admit_temporary_lsp_collection(request)?;
                        self.owners_admitted = true;
                    }
                    let required = request_capacity(request, self.seen.len(), 1)?;
                    request.reserve_set(&mut self.seen, &mut self.seen_capacity, required)?;
                    admit_temporary_lsp_scalar(request)?;
                    request.nodes(1)?;
                    self.seen.insert(key);
                    let path = request.copy_temporary_text(path)?;
                    admit_temporary_lsp_scalar(request)?;
                    request.push_vec(&mut self.files, &mut self.files_capacity, path)?;
                }
            }
            Ok::<_, QueryError>(())
        })();
        session_files
            .retire_with_request(request)
            .map_err(QueryError::from)
            .and(collected)
    }
}

pub(super) fn insert_text_entry(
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

pub(super) fn insert_version_entry(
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

pub(super) fn remove_entry<V>(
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

pub(super) fn publish(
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

pub(super) fn copy_document_maps(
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

pub(super) fn prepare_documents(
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

pub(super) fn prepare_publications(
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
        precharge_transition_entries(
            request,
            current,
            document_uris.len(),
            versions.len(),
            publications.len(),
            precharged_entries,
        )?;
        let next_uris = next_published_uris(request, &publications)?;
        let stale_uris = sorted_stale_uris(request, current.published_uris, &next_uris)?;
        admit_scalar_collection_owner(request)?;
        let mut bodies = Vec::new();
        let mut capacity = 0;
        let body_count = request_capacity(request, stale_uris.len(), publications.len())?;
        request.reserve_vec(&mut bodies, &mut capacity, body_count)?;
        for uri in stale_uris {
            push_diagnostics_notification(
                request,
                &mut bodies,
                &mut capacity,
                &EmptyDiagnostics {
                    diagnostics: &[],
                    uri: &uri,
                },
            )?;
        }
        for (_, params) in publications {
            push_diagnostics_notification(request, &mut bodies, &mut capacity, &params)?;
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

pub(super) fn document_entry_count(
    request: &CompilerRequest,
    document_uris: usize,
    versions: usize,
    published_uris: usize,
) -> Result<usize, CompilerError> {
    let documents = request_capacity(request, document_uris, versions)?;
    request_capacity(request, documents, published_uris)
}

pub(super) fn precharge_document_entry_retirement(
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

pub(super) fn diagnostic_publications<'diagnostics>(
    request: &CompilerRequest,
    view: WorkspaceView<'_>,
    document_uris: &HashMap<String, String>,
    versions: &HashMap<String, i64>,
    diagnostics: &'diagnostics [FileDiagnostic],
) -> Result<Vec<(String, DiagnosticPublication<'diagnostics>)>, QueryError> {
    request.work(1)?;
    let mut by_file = diagnostics_by_file(request, view, diagnostics)?;

    // One notification per file: an editor clears a file's squiggles only when told it has none.
    let mut workspace = WorkspaceFiles::default();
    for session in view.sessions() {
        workspace.add_session(request, session)?;
    }
    if !workspace.files.is_empty() {
        admit_scalar_collection_owner(request)?;
    }
    let mut publications = Vec::new();
    let mut publications_capacity = 0;
    request.reserve_vec(
        &mut publications,
        &mut publications_capacity,
        workspace.files.len(),
    )?;
    for file in workspace.files {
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

fn precharge_transition_entries(
    request: &CompilerRequest,
    current: DocumentState<'_>,
    document_uris: usize,
    versions: usize,
    publications: usize,
    precharged_entries: usize,
) -> Result<(), CompilerError> {
    let current_entries = document_entry_count(
        request,
        current.document_uris.len(),
        current.versions.len(),
        current.published_uris.len(),
    )?;
    let staged_entries = document_entry_count(request, document_uris, versions, publications)?;
    let transition_entries = current_entries.max(staged_entries);
    let additional_entries = transition_entries
        .checked_sub(precharged_entries)
        .ok_or_else(|| request.fail(CompilerError::Invalidated))?;
    precharge_document_entry_retirement(request, additional_entries)
}

fn next_published_uris(
    request: &CompilerRequest,
    publications: &[(String, DiagnosticPublication<'_>)],
) -> Result<HashMap<String, String>, QueryError> {
    admit_temporary_lsp_collection(request)?;
    let mut next_uris = HashMap::new();
    let mut next_uris_capacity = 0;
    request.reserve_map(&mut next_uris, &mut next_uris_capacity, publications.len())?;
    for (key, params) in publications {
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
    Ok(next_uris)
}

fn sorted_stale_uris(
    request: &CompilerRequest,
    published_uris: &HashMap<String, String>,
    next_uris: &HashMap<String, String>,
) -> Result<Vec<String>, QueryError> {
    admit_temporary_lsp_collection(request)?;
    let mut stale_uris = Vec::new();
    let mut stale_uris_capacity = 0;
    for (key, uri) in published_uris {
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
    Ok(stale_uris)
}

fn push_diagnostics_notification<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    bodies: &mut Vec<String>,
    capacity: &mut u64,
    params: &T,
) -> Result<(), QueryError> {
    request.work(1)?;
    admit_scalar_owner(request)?;
    let body = prepare_json(
        request,
        &Notification {
            jsonrpc: "2.0",
            method: "textDocument/publishDiagnostics",
            params,
        },
    )?;
    admit_scalar_owner(request)?;
    request.push_vec(bodies, capacity, body)?;
    Ok(())
}

fn diagnostics_by_file<'diagnostics>(
    request: &CompilerRequest,
    view: WorkspaceView<'_>,
    diagnostics: &'diagnostics [FileDiagnostic],
) -> Result<DiagnosticGroups<'diagnostics>, QueryError> {
    if !diagnostics.is_empty() {
        admit_temporary_lsp_collection(request)?;
        admit_temporary_lsp_collection(request)?;
    }
    let mut by_file: DiagnosticGroups<'diagnostics> = HashMap::new();
    let mut by_file_capacity = 0;
    let mut positions_by_spelling: HashMap<&str, SourcePositions<'_>> = HashMap::new();
    let mut positions_capacity = 0;
    let projected: Result<(), QueryError> = (|| {
        for (index, diagnostic) in diagnostics.iter().enumerate() {
            request.work(1)?;
            let file = &diagnostic.file;
            let key = version_key_with_request(request, file)?;
            let positions = cached_positions(
                request,
                view,
                &mut positions_by_spelling,
                &mut positions_capacity,
                index,
                file,
            )?;
            let severity = match diagnostic.diagnostic.severity {
                Severity::Error => 1,
                Severity::Warning => 2,
            };
            let (start, end) = positions.utf16_span(diagnostic.diagnostic.span)?;
            let (mine, capacity) =
                diagnostic_group(request, &mut by_file, &mut by_file_capacity, &key)?;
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
    Ok(by_file)
}

fn cached_positions<'positions, 'diagnostics, 'view>(
    request: &'view CompilerRequest,
    view: WorkspaceView<'view>,
    positions_by_spelling: &'positions mut HashMap<&'diagnostics str, SourcePositions<'view>>,
    positions_capacity: &mut u64,
    index: usize,
    file: &'diagnostics str,
) -> Result<&'positions SourcePositions<'view>, QueryError> {
    request.lookup(request_size(request, file.len())?)?;
    if !positions_by_spelling.contains_key(file) {
        let required = request_capacity(request, positions_by_spelling.len(), 1)?;
        request.reserve_map(positions_by_spelling, positions_capacity, required)?;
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
    positions_by_spelling.get(file).ok_or_else(|| {
        request_error(
            request,
            format_args!("diagnostic position index is missing"),
        )
    })
}

fn diagnostic_group<'groups, 'diagnostics>(
    request: &CompilerRequest,
    by_file: &'groups mut DiagnosticGroups<'diagnostics>,
    by_file_capacity: &mut u64,
    key: &str,
) -> Result<&'groups mut (Vec<LspDiagnostic<'diagnostics>>, u64), QueryError> {
    request.lookup(request_size(request, key.len())?)?;
    if !by_file.contains_key(key) {
        let required = request_capacity(request, by_file.len(), 1)?;
        request.reserve_map(by_file, by_file_capacity, required)?;
        let owned_key = request.copy_temporary_text(key)?;
        charge_owned_text_retirement_walk(request, &owned_key)?;
        admit_temporary_lsp_collection(request)?;
        admit_temporary_lsp_scalar(request)?;
        request.nodes(1)?;
        by_file.insert(owned_key, (Vec::new(), 0));
    }
    request.lookup(request_size(request, key.len())?)?;
    by_file
        .get_mut(key)
        .ok_or_else(|| request_error(request, format_args!("diagnostic file group is missing")))
}
