use serde::Serialize;
use serde::ser::SerializeSeq;

use super::retirement::RetireWithRequest;
use super::{At, FileDiagnostic, SourcePositions};
use crate::compiler_control::materialize::{
    Budget, OwnedText, admit_aggregate_owner, admit_collection_shell, reserve_vec,
    retire_aggregate_owner, retire_collection, retire_owned_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::{self, ModuleData};

/// Diagnostics as SARIF 2.1.0, for code scanning and CI interop.
///
/// SARIF is an interchange format, never the internal model. This projects the
/// diagnostics every other frontend receives into SARIF locations and fixes.
pub fn sarif(
    found: &[FileDiagnostic],
    sources: &[(String, String)],
) -> Result<String, CompilerError> {
    super::publish_unbounded(|request| sarif_with_request(request, found, sources))
}

fn sarif_with_request(
    request: &CompilerRequest,
    found: &[FileDiagnostic],
    sources: &[(String, String)],
) -> Result<String, CompilerError> {
    let report = prepare_report(request, found, SarifSources::OwnedPairs(sources))?;
    let mut answer = request.answer()?;
    answer.push_json_pretty(&report)?;
    let rendered = answer.finish()?;
    report.retire_with_request()?;
    Ok(rendered)
}

/// A metered SARIF 2.1.0 report that serializes without an intermediate JSON tree.
///
/// Call [`SarifReport::retire_with_request`] after serialization and before
/// publishing the request that prepared this report.
#[must_use = "retire the SARIF report before publishing its compiler request"]
pub struct SarifReport<'source, 'request> {
    request: &'request CompilerRequest,
    found: &'source [FileDiagnostic],
    rules: Vec<PreparedRule>,
    files: Vec<PreparedFile>,
    results: Vec<PreparedResult>,
}

impl SarifReport<'_, '_> {
    /// Retires this report through the request that prepared it.
    pub fn retire_with_request(self) -> Result<(), CompilerError> {
        let Self {
            request,
            found: _,
            rules,
            files,
            results,
        } = self;
        let meter = request.control();
        retire_prepared_rules(meter, rules)?;
        retire_prepared_files(meter, files)?;
        retire_prepared_results(meter, results)?;
        retire_aggregate_owner(meter)
    }
}

/// An owned metered SARIF report for a response that outlives query assembly.
#[doc(hidden)]
#[must_use = "retire the owned SARIF report before publishing its compiler request"]
pub struct OwnedSarifReport<'request> {
    request: &'request CompilerRequest,
    found: Vec<FileDiagnostic>,
    rules: Vec<PreparedRule>,
    files: Vec<PreparedFile>,
    results: Vec<PreparedResult>,
}

impl OwnedSarifReport<'_> {
    #[doc(hidden)]
    pub fn retire_with_request(self) -> Result<(), CompilerError> {
        let Self {
            request,
            found,
            rules,
            files,
            results,
        } = self;
        found.retire_with_request(request)?;
        retire_prepared_rules(request.control(), rules)?;
        retire_prepared_files(request.control(), files)?;
        retire_prepared_results(request.control(), results)?;
        retire_aggregate_owner(request.control())
    }
}

impl RetireWithRequest for OwnedSarifReport<'_> {
    fn retire_with_request(self, _request: &CompilerRequest) -> Result<(), CompilerError> {
        OwnedSarifReport::retire_with_request(self)
    }
}

/// Prepares diagnostics as SARIF under the operation that will publish them.
pub fn sarif_report_with_request<'source, 'request>(
    request: &'request CompilerRequest,
    found: &'source [FileDiagnostic],
    modules: &'source [ModuleData],
) -> Result<SarifReport<'source, 'request>, CompilerError> {
    prepare_report(request, found, SarifSources::Modules(modules))
}

/// Prepares an owned report for a streaming protocol response.
#[doc(hidden)]
pub fn owned_sarif_report_with_request<'request>(
    request: &'request CompilerRequest,
    found: Vec<FileDiagnostic>,
    sources: &[(&str, &str)],
) -> Result<OwnedSarifReport<'request>, CompilerError> {
    let prepared = prepare_parts(request, &found, SarifSources::BorrowedPairs(sources))?;
    prepared.into_owned(request, found)
}

#[derive(Clone, Copy)]
enum SarifSources<'a> {
    OwnedPairs(&'a [(String, String)]),
    BorrowedPairs(&'a [(&'a str, &'a str)]),
    Modules(&'a [ModuleData]),
}

impl<'source> SarifSources<'source> {
    fn prepare<'request>(
        self,
        prepared: &mut Preparation<'source, 'request>,
        after: &mut dyn FnMut(PreparationEvent) -> Result<(), CompilerError>,
    ) -> Result<(), CompilerError> {
        match self {
            Self::OwnedPairs(sources) => {
                for (path, source) in sources {
                    prepared.push_source(path, source)?;
                    after(PreparationEvent::Source)?;
                }
            }
            Self::BorrowedPairs(sources) => {
                for &(path, source) in sources {
                    prepared.push_source(path, source)?;
                    after(PreparationEvent::Source)?;
                }
            }
            Self::Modules(modules) => {
                for module in modules {
                    prepared.push_source(&module.path, &module.source)?;
                    after(PreparationEvent::Source)?;
                }
            }
        }
        Ok(())
    }
}

struct PreparedSource<'a> {
    key: String,
    source: &'a str,
}

struct WorkingFile<'request> {
    key: String,
    uri: String,
    positions: SourcePositions<'request>,
}

struct PreparedFile {
    uri: String,
}

struct PreparedResult {
    file: usize,
    fixes: Vec<PreparedFix>,
}

struct PreparedFix {
    index: usize,
    regions: Vec<SarifRegion>,
}

struct PreparedRule {
    code: &'static str,
    explanation: Option<&'static str>,
    summary: &'static str,
}

struct PreparedReport {
    rules: Vec<PreparedRule>,
    files: Vec<PreparedFile>,
    results: Vec<PreparedResult>,
}

struct Preparation<'source, 'request> {
    request: &'request CompilerRequest,
    sources: OwnedVec<PreparedSource<'source>>,
    rules: OwnedVec<PreparedRule>,
    files: OwnedVec<WorkingFile<'request>>,
    results: OwnedVec<PreparedResult>,
}

struct OwnedVec<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> OwnedVec<T> {
    fn new(meter: &dyn Budget) -> Result<Self, CompilerError> {
        admit_collection_shell(meter)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn reserve_slot(&mut self, meter: &dyn Budget) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| meter.overflow_error())?;
        meter.work(1)?;
        reserve_vec(meter, &mut self.values, &mut self.capacity, required)
    }

    fn push_reserved(&mut self, value: T) {
        self.values.push(value);
    }

    fn into_values(self) -> Vec<T> {
        self.values
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PreparationEvent {
    Source,
    Result,
}

impl<'source, 'request> Preparation<'source, 'request> {
    fn new(request: &'request CompilerRequest) -> Result<Self, CompilerError> {
        let meter = request.control();
        admit_aggregate_owner(meter)?;
        let sources = OwnedVec::new(meter)?;
        let rules = OwnedVec::new(meter)?;
        let files = OwnedVec::new(meter)?;
        let results = OwnedVec::new(meter)?;
        Ok(Self {
            request,
            sources,
            rules,
            files,
            results,
        })
    }

    fn push_source(&mut self, path: &str, source: &'source str) -> Result<(), CompilerError> {
        let meter = self.request.control();
        self.sources.reserve_slot(meter)?;
        admit_aggregate_owner(meter)?;
        let key = project::file_key_with_budget(meter, path)?;
        self.sources.push_reserved(PreparedSource { key, source });
        Ok(())
    }

    fn prepare_file(&mut self, file: &str) -> Result<usize, CompilerError> {
        let meter = self.request.control();
        let key = project::file_key_with_budget(meter, file)?;
        for (index, prepared) in self.files.values.iter().enumerate() {
            if text_eq(meter, &prepared.key, &key)? {
                retire_owned_text(meter, key)?;
                return Ok(index);
            }
        }
        let mut source = "";
        for prepared in &self.sources.values {
            if text_eq(meter, &prepared.key, &key)? {
                source = prepared.source;
                break;
            }
        }
        self.files.reserve_slot(meter)?;
        admit_aggregate_owner(meter)?;
        let prepared = WorkingFile {
            key,
            uri: file_uri_with_request(self.request, file)?,
            positions: SourcePositions::new(self.request, source)?,
        };
        let index = self.files.values.len();
        self.files.push_reserved(prepared);
        Ok(index)
    }

    fn finish(self) -> Result<PreparedReport, CompilerError> {
        let Self {
            request,
            sources,
            rules,
            files,
            results,
        } = self;
        retire_sources(request.control(), sources)?;
        let files = finish_files(request, files)?;
        admit_aggregate_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(PreparedReport {
            rules: rules.into_values(),
            files: files.into_values(),
            results: results.into_values(),
        })
    }

    fn abort(self, error: CompilerError) -> Result<PreparedReport, CompilerError> {
        let stopped = self.request.poll().err();
        if let Some(stopped) = stopped {
            drop(self);
            return Err(stopped);
        }
        let Self {
            request,
            sources,
            rules,
            files,
            results,
        } = self;
        let meter = request.control();
        retire_sources(meter, sources)?;
        retire_rules(meter, rules)?;
        retire_working_files(request, files)?;
        retire_results(meter, results)?;
        retire_aggregate_owner(meter)?;
        Err(error)
    }
}

impl PreparedReport {
    fn into_borrowed<'source, 'request>(
        self,
        request: &'request CompilerRequest,
        found: &'source [FileDiagnostic],
    ) -> Result<SarifReport<'source, 'request>, CompilerError> {
        admit_aggregate_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(SarifReport {
            request,
            found,
            rules: self.rules,
            files: self.files,
            results: self.results,
        })
    }

    fn into_owned<'request>(
        self,
        request: &'request CompilerRequest,
        found: Vec<FileDiagnostic>,
    ) -> Result<OwnedSarifReport<'request>, CompilerError> {
        admit_aggregate_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(OwnedSarifReport {
            request,
            found,
            rules: self.rules,
            files: self.files,
            results: self.results,
        })
    }
}

fn prepare_report<'source, 'request>(
    request: &'request CompilerRequest,
    found: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
) -> Result<SarifReport<'source, 'request>, CompilerError> {
    let prepared = prepare_parts(request, found, sources)?;
    prepared.into_borrowed(request, found)
}

fn prepare_parts<'source>(
    request: &CompilerRequest,
    found: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
) -> Result<PreparedReport, CompilerError> {
    prepare_parts_with_hook(request, found, sources, &mut |_| Ok(()))
}

fn prepare_parts_with_hook<'source>(
    request: &CompilerRequest,
    found: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
    after: &mut dyn FnMut(PreparationEvent) -> Result<(), CompilerError>,
) -> Result<PreparedReport, CompilerError> {
    let mut prepared = Preparation::new(request)?;
    let result = (|| {
        sources.prepare(&mut prepared, after)?;
        for entry in found {
            let meter = request.control();
            let code = entry.diagnostic.code;
            let mut seen = false;
            for prior in &prepared.rules.values {
                if text_eq(meter, prior.code, code)? {
                    seen = true;
                    break;
                }
            }
            if !seen {
                let explanation = crate::explain::explain_with_request(request, code)?;
                let summary = match explanation {
                    Some(text) => first_line_with_request(request, text)?.unwrap_or(code),
                    None => code,
                };
                prepared.rules.reserve_slot(meter)?;
                admit_aggregate_owner(meter)?;
                prepared.rules.push_reserved(PreparedRule {
                    code,
                    explanation,
                    summary,
                });
            }

            let file = prepared.prepare_file(&entry.file)?;
            let mut fixes = OwnedVec::new(meter)?;
            for (index, fix) in entry.diagnostic.fixits.iter().enumerate() {
                meter.work(1)?;
                if fix.edits.is_empty() {
                    continue;
                }
                let mut regions = OwnedVec::new(meter)?;
                for edit in &fix.edits {
                    let (start, end) = prepared.files.values[file]
                        .positions
                        .scalar_span(edit.span)?;
                    regions.reserve_slot(meter)?;
                    admit_aggregate_owner(meter)?;
                    regions.push_reserved(sarif_region(start, end));
                }
                fixes.reserve_slot(meter)?;
                admit_aggregate_owner(meter)?;
                fixes.push_reserved(PreparedFix {
                    index,
                    regions: regions.into_values(),
                });
            }
            prepared.results.reserve_slot(meter)?;
            admit_aggregate_owner(meter)?;
            prepared.results.push_reserved(PreparedResult {
                file,
                fixes: fixes.into_values(),
            });
            after(PreparationEvent::Result)?;
        }
        request.poll()
    })();
    match result {
        Ok(()) => prepared.finish(),
        Err(error) => prepared.abort(error),
    }
}

fn first_line_with_request(
    request: &CompilerRequest,
    text: &'static str,
) -> Result<Option<&'static str>, CompilerError> {
    if text.is_empty() {
        request.poll()?;
        return Ok(None);
    }
    let meter = request.control();
    let mut prior_was_carriage_return = false;
    for (index, byte) in text.bytes().enumerate() {
        meter.work(1)?;
        if byte == b'\n' {
            let end = if prior_was_carriage_return {
                index - 1
            } else {
                index
            };
            request.poll()?;
            return Ok(Some(&text[..end]));
        }
        prior_was_carriage_return = byte == b'\r';
    }
    request.poll()?;
    Ok(Some(text))
}

fn finish_files<'request>(
    request: &'request CompilerRequest,
    files: OwnedVec<WorkingFile<'request>>,
) -> Result<OwnedVec<PreparedFile>, CompilerError> {
    let meter = request.control();
    let mut prepared = OwnedVec::new(meter)?;
    retire_collection(meter, files.values.into_iter(), true, |meter, file| {
        prepared.reserve_slot(meter)?;
        admit_aggregate_owner(meter)?;
        retire_aggregate_owner(meter)?;
        let WorkingFile {
            key,
            uri,
            positions,
        } = file;
        positions.retire_with_request(request)?;
        retire_owned_text(meter, key)?;
        prepared.push_reserved(PreparedFile { uri });
        Ok(())
    })?;
    Ok(prepared)
}

fn retire_sources(
    meter: &dyn Budget,
    sources: OwnedVec<PreparedSource<'_>>,
) -> Result<(), CompilerError> {
    retire_collection(meter, sources.values.into_iter(), true, |meter, source| {
        retire_aggregate_owner(meter)?;
        retire_owned_text(meter, source.key)
    })
}

fn retire_rules(meter: &dyn Budget, rules: OwnedVec<PreparedRule>) -> Result<(), CompilerError> {
    retire_prepared_rules(meter, rules.values)
}

fn retire_prepared_rules(
    meter: &dyn Budget,
    rules: Vec<PreparedRule>,
) -> Result<(), CompilerError> {
    retire_collection(meter, rules.into_iter(), true, |meter, _rule| {
        retire_aggregate_owner(meter)
    })
}

fn retire_prepared_files(
    meter: &dyn Budget,
    files: Vec<PreparedFile>,
) -> Result<(), CompilerError> {
    retire_collection(meter, files.into_iter(), true, |meter, file| {
        retire_aggregate_owner(meter)?;
        retire_owned_text(meter, file.uri)
    })
}

fn retire_working_files(
    request: &CompilerRequest,
    files: OwnedVec<WorkingFile<'_>>,
) -> Result<(), CompilerError> {
    let meter = request.control();
    retire_collection(meter, files.values.into_iter(), true, |meter, file| {
        retire_aggregate_owner(meter)?;
        let WorkingFile {
            key,
            uri,
            positions,
        } = file;
        positions.retire_with_request(request)?;
        retire_owned_text(meter, key)?;
        retire_owned_text(meter, uri)
    })
}

fn retire_results(
    meter: &dyn Budget,
    results: OwnedVec<PreparedResult>,
) -> Result<(), CompilerError> {
    retire_prepared_results(meter, results.values)
}

fn retire_prepared_results(
    meter: &dyn Budget,
    results: Vec<PreparedResult>,
) -> Result<(), CompilerError> {
    retire_collection(meter, results.into_iter(), true, |meter, result| {
        retire_aggregate_owner(meter)?;
        retire_fixes(meter, result.fixes)
    })
}

fn retire_fixes(meter: &dyn Budget, fixes: Vec<PreparedFix>) -> Result<(), CompilerError> {
    retire_collection(meter, fixes.into_iter(), true, |meter, fix| {
        retire_aggregate_owner(meter)?;
        retire_regions(meter, fix.regions)
    })
}

fn retire_regions(meter: &dyn Budget, regions: Vec<SarifRegion>) -> Result<(), CompilerError> {
    retire_collection(meter, regions.into_iter(), true, |meter, _| {
        retire_aggregate_owner(meter)
    })
}

#[derive(Serialize)]
struct SarifLog<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    runs: [SarifRun<'a>; 1],
    version: &'static str,
}

#[derive(Serialize)]
struct SarifRun<'a> {
    results: SarifResults<'a>,
    tool: SarifTool<'a>,
}

#[derive(Serialize)]
struct SarifTool<'a> {
    driver: SarifDriver<'a>,
}

#[derive(Serialize)]
struct SarifDriver<'a> {
    #[serde(rename = "informationUri")]
    information_uri: &'static str,
    name: &'static str,
    rules: SarifRules<'a>,
    version: &'static str,
}

struct SarifRules<'a>(&'a [PreparedRule]);

#[derive(Serialize)]
struct SarifRule<'a> {
    #[serde(rename = "fullDescription", skip_serializing_if = "Option::is_none")]
    full_description: Option<SarifText<'a>>,
    id: &'a str,
    name: &'a str,
    #[serde(rename = "shortDescription")]
    short_description: SarifText<'a>,
}

#[derive(Serialize)]
struct SarifText<'a> {
    text: &'a str,
}

impl Serialize for SarifRules<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut rules = serializer.serialize_seq(Some(self.0.len()))?;
        for rule in self.0 {
            rules.serialize_element(&SarifRule {
                id: rule.code,
                name: rule.code,
                short_description: SarifText { text: rule.summary },
                full_description: rule.explanation.map(|text| SarifText { text }),
            })?;
        }
        rules.end()
    }
}

#[derive(Clone, Copy)]
struct SarifResults<'a> {
    found: &'a [FileDiagnostic],
    files: &'a [PreparedFile],
    prepared: &'a [PreparedResult],
}

impl Serialize for SarifResults<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut results = serializer.serialize_seq(Some(self.found.len()))?;
        for (entry, prepared) in self.found.iter().zip(self.prepared) {
            results.serialize_element(&SarifResult {
                entry,
                file: &self.files[prepared.file],
                prepared,
            })?;
        }
        results.end()
    }
}

struct SarifResult<'a> {
    entry: &'a FileDiagnostic,
    file: &'a PreparedFile,
    prepared: &'a PreparedResult,
}

#[derive(Serialize)]
struct SarifResultFields<'a> {
    fixes: SarifFixes<'a>,
    level: &'static str,
    locations: [SarifLocation<'a>; 1],
    message: SarifText<'a>,
    #[serde(rename = "ruleId")]
    rule_id: &'a str,
}

#[derive(Serialize)]
struct SarifLocation<'a> {
    #[serde(rename = "physicalLocation")]
    physical_location: SarifPhysicalLocation<'a>,
}

#[derive(Serialize)]
struct SarifPhysicalLocation<'a> {
    #[serde(rename = "artifactLocation")]
    artifact_location: SarifArtifactLocation<'a>,
    region: SarifRegion,
}

#[derive(Serialize)]
struct SarifArtifactLocation<'a> {
    uri: &'a str,
}

#[derive(Clone, Copy, Serialize)]
struct SarifRegion {
    #[serde(rename = "endColumn")]
    end_column: u32,
    #[serde(rename = "endLine")]
    end_line: u32,
    #[serde(rename = "startColumn")]
    start_column: u32,
    #[serde(rename = "startLine")]
    start_line: u32,
}

impl Serialize for SarifResult<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let entry = self.entry;
        SarifResultFields {
            rule_id: entry.diagnostic.code,
            level: match entry.diagnostic.severity {
                crate::diagnostics::Severity::Error => "error",
                crate::diagnostics::Severity::Warning => "warning",
            },
            message: SarifText {
                text: &entry.diagnostic.message,
            },
            fixes: SarifFixes {
                fixits: &entry.diagnostic.fixits,
                prepared: &self.prepared.fixes,
                uri: &self.file.uri,
            },
            locations: [SarifLocation {
                physical_location: SarifPhysicalLocation {
                    artifact_location: SarifArtifactLocation {
                        uri: &self.file.uri,
                    },
                    region: sarif_region(entry.start, entry.end),
                },
            }],
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Copy)]
struct SarifFixes<'a> {
    fixits: &'a [crate::diagnostics::FixIt],
    prepared: &'a [PreparedFix],
    uri: &'a str,
}

impl Serialize for SarifFixes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut fixes = serializer.serialize_seq(Some(self.prepared.len()))?;
        for prepared in self.prepared {
            let fix = &self.fixits[prepared.index];
            fixes.serialize_element(&SarifFix {
                message: &fix.message,
                edits: &fix.edits,
                regions: &prepared.regions,
                uri: self.uri,
            })?;
        }
        fixes.end()
    }
}

struct SarifFix<'a> {
    message: &'a str,
    edits: &'a [crate::diagnostics::TextEdit],
    regions: &'a [SarifRegion],
    uri: &'a str,
}

#[derive(Serialize)]
struct SarifFixFields<'a> {
    #[serde(rename = "artifactChanges")]
    artifact_changes: [SarifArtifactChange<'a>; 1],
    description: SarifText<'a>,
}

#[derive(Serialize)]
struct SarifArtifactChange<'a> {
    #[serde(rename = "artifactLocation")]
    artifact_location: SarifArtifactLocation<'a>,
    replacements: SarifReplacements<'a>,
}

impl Serialize for SarifFix<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        SarifFixFields {
            description: SarifText { text: self.message },
            artifact_changes: [SarifArtifactChange {
                artifact_location: SarifArtifactLocation { uri: self.uri },
                replacements: SarifReplacements {
                    edits: self.edits,
                    regions: self.regions,
                },
            }],
        }
        .serialize(serializer)
    }
}

#[derive(Clone, Copy)]
struct SarifReplacements<'a> {
    edits: &'a [crate::diagnostics::TextEdit],
    regions: &'a [SarifRegion],
}

impl Serialize for SarifReplacements<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        let mut replacements = serializer.serialize_seq(Some(self.edits.len()))?;
        for (edit, region) in self.edits.iter().zip(self.regions) {
            replacements.serialize_element(&SarifReplacement {
                deleted_region: *region,
                inserted_content: SarifText {
                    text: &edit.replacement,
                },
            })?;
        }
        replacements.end()
    }
}

#[derive(Serialize)]
struct SarifReplacement<'a> {
    #[serde(rename = "deletedRegion")]
    deleted_region: SarifRegion,
    #[serde(rename = "insertedContent")]
    inserted_content: SarifText<'a>,
}

fn sarif_region(start: At, end: At) -> SarifRegion {
    SarifRegion {
        start_line: start.line + 1,
        start_column: start.column + 1,
        end_line: end.line + 1,
        end_column: end.column + 1,
    }
}

impl Serialize for SarifReport<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        report_view(self.found, &self.rules, &self.files, &self.results).serialize(serializer)
    }
}

impl Serialize for OwnedSarifReport<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        report_view(&self.found, &self.rules, &self.files, &self.results).serialize(serializer)
    }
}

fn report_view<'a>(
    found: &'a [FileDiagnostic],
    rules: &'a [PreparedRule],
    files: &'a [PreparedFile],
    results: &'a [PreparedResult],
) -> SarifLog<'a> {
    SarifLog {
        schema: "https://json.schemastore.org/sarif-2.1.0.json",
        version: "2.1.0",
        runs: [SarifRun {
            tool: SarifTool {
                driver: SarifDriver {
                    name: "wzi",
                    version: env!("CARGO_PKG_VERSION"),
                    information_uri: "https://github.com/wizards-ecosystem/wizards-ink",
                    rules: SarifRules(rules),
                },
            },
            results: SarifResults {
                found,
                files,
                prepared: results,
            },
        }],
    }
}

/// A failure to run at all, as SARIF.
///
/// SARIF has a place for this: an invocation that was not successful, with a
/// notification saying why. A CI consumer that gets prose on stderr instead has
/// nothing to show and no way to tell this apart from a clean run.
pub fn sarif_failure(code: &str, message: &str) -> Result<String, CompilerError> {
    super::publish_unbounded(|request| sarif_failure_with_request(request, code, message))
}

#[doc(hidden)]
pub fn sarif_failure_with_request(
    request: &CompilerRequest,
    code: &str,
    message: &str,
) -> Result<String, CompilerError> {
    let failure = SarifFailureLog {
        schema: "https://json.schemastore.org/sarif-2.1.0.json",
        version: "2.1.0",
        runs: [SarifFailureRun {
            invocations: [SarifInvocation {
                execution_successful: false,
                tool_execution_notifications: [SarifNotification {
                    descriptor: SarifDescriptor { id: code },
                    level: "error",
                    message: SarifText { text: message },
                }],
            }],
            results: [],
            tool: SarifTool {
                driver: SarifDriver {
                    information_uri: "https://github.com/wizards-ecosystem/wizards-ink",
                    name: "wzi",
                    rules: SarifRules(&[]),
                    version: env!("CARGO_PKG_VERSION"),
                },
            },
        }],
    };
    let mut answer = request.answer()?;
    answer.push_json_pretty(&failure)?;
    answer.finish()
}

#[derive(Serialize)]
struct SarifFailureLog<'a> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    runs: [SarifFailureRun<'a>; 1],
    version: &'static str,
}

#[derive(Serialize)]
struct SarifFailureRun<'a> {
    invocations: [SarifInvocation<'a>; 1],
    results: [(); 0],
    tool: SarifTool<'static>,
}

#[derive(Serialize)]
struct SarifInvocation<'a> {
    #[serde(rename = "executionSuccessful")]
    execution_successful: bool,
    #[serde(rename = "toolExecutionNotifications")]
    tool_execution_notifications: [SarifNotification<'a>; 1],
}

#[derive(Serialize)]
struct SarifNotification<'a> {
    descriptor: SarifDescriptor<'a>,
    level: &'static str,
    message: SarifText<'a>,
}

#[derive(Serialize)]
struct SarifDescriptor<'a> {
    id: &'a str,
}

/// SARIF wants a URI, and a Windows path is not one.
fn file_uri_with_request(request: &CompilerRequest, path: &str) -> Result<String, CompilerError> {
    let meter = request.control();
    let mut uri = OwnedText::default();
    if path.starts_with("file://") {
        uri.append(meter, path)?;
        return Ok(uri.into_inner());
    }
    if path.starts_with(['/', '\\']) {
        uri.append(meter, "file://")?;
    } else if path.len() > 1 && path.as_bytes()[1] == b':' {
        uri.append(meter, "file:///")?;
    }
    for character in path.chars() {
        meter.work(1)?;
        match character {
            '\\' => uri.append(meter, "/")?,
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' | '/' | ':' => {
                let mut encoded = [0; 4];
                uri.append(meter, character.encode_utf8(&mut encoded))?;
            }
            other => {
                let mut encoded = [0; 4];
                for byte in other.encode_utf8(&mut encoded).bytes() {
                    uri.append_format(meter, format_args!("%{byte:02X}"))?;
                }
            }
        }
    }
    meter.poll()?;
    Ok(uri.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compiler_control::{CompilerError, CompilerLimits, CompilerProfile, CompilerUsage};
    use crate::diagnostics::{Applicability, Diagnostic};
    use crate::span::Span;

    fn diagnostic(with_empty_fix: bool) -> Vec<FileDiagnostic> {
        let mut diagnostic = Diagnostic::error("not-iterable", Span::new(0, 0), "cannot iterate");
        if with_empty_fix {
            diagnostic = diagnostic.with_fixit(
                "no replacement",
                Vec::new(),
                Applicability::MachineApplicable,
            );
        }
        vec![FileDiagnostic {
            file: "main.wzi".to_owned(),
            start: At { line: 0, column: 0 },
            end: At { line: 0, column: 0 },
            diagnostic,
        }]
    }

    fn diagnostic_with_edit() -> Vec<FileDiagnostic> {
        let edit = crate::diagnostics::TextEdit {
            span: Span::new(0, 1),
            replacement: "y".to_owned(),
        };
        vec![FileDiagnostic {
            file: "main.wzi".to_owned(),
            start: At { line: 0, column: 0 },
            end: At { line: 0, column: 1 },
            diagnostic: Diagnostic::error("replace-value", Span::new(0, 1), "replace value")
                .with_fixit(
                    "replace value",
                    vec![edit],
                    Applicability::MachineApplicable,
                ),
        }]
    }

    fn request_for(usage: CompilerUsage) -> CompilerRequest {
        CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                answer_bytes: usage.answer_bytes,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        )
    }

    #[test]
    fn serialized_report_retires_every_prepared_owner_before_publication() {
        let found = diagnostic(true);
        let sources = vec![("main.wzi".to_owned(), String::new())];

        let retirement = CompilerRequest::new(CompilerProfile::default());
        let report = prepare_report(&retirement, &found, SarifSources::OwnedPairs(&sources))
            .expect("report prepares");
        let mut answer = retirement.answer().unwrap();
        answer.push_json_pretty(&report).unwrap();
        let rendered = answer.finish().unwrap();
        let before_retirement = retirement.usage();
        report.retire_with_request().unwrap();
        assert!(retirement.usage().work > before_retirement.work);
        retirement.try_publish().unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&rendered).unwrap()["runs"][0]["results"]
                .as_array()
                .unwrap()
                .len(),
            1
        );

        let measured = CompilerRequest::new(CompilerProfile::default());
        let rendered = sarif_with_request(&measured, &found, &sources).unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert_eq!(usage.answer_bytes, rendered.len() as u64);
        measured.try_publish().unwrap();

        let exact = request_for(usage);
        assert_eq!(
            sarif_with_request(&exact, &found, &sources).unwrap(),
            rendered
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for available in [
            CompilerUsage {
                work: usage.work - 1,
                ..usage
            },
            CompilerUsage {
                storage: usage.storage - 1,
                ..usage
            },
            CompilerUsage {
                answer_bytes: usage.answer_bytes - 1,
                ..usage
            },
        ] {
            let refused = request_for(available);
            let error = sarif_with_request(&refused, &found, &sources).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.try_publish(), Err(error));
        }
    }

    #[test]
    fn failure_sarif_has_a_controlled_exact_answer_boundary() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let rendered =
            sarif_failure_with_request(&measured, "compiler-cancelled", "cancelled").unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        assert_eq!(usage.answer_bytes, rendered.len() as u64);
        measured.try_publish().unwrap();

        let parsed: serde_json::Value = serde_json::from_str(&rendered).unwrap();
        let invocation = &parsed["runs"][0]["invocations"][0];
        assert_eq!(invocation["executionSuccessful"], false);
        assert_eq!(
            invocation["toolExecutionNotifications"][0]["descriptor"]["id"],
            "compiler-cancelled"
        );

        let exact = request_for(usage);
        assert_eq!(
            sarif_failure_with_request(&exact, "compiler-cancelled", "cancelled").unwrap(),
            rendered
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let refused = request_for(CompilerUsage {
            answer_bytes: usage.answer_bytes - 1,
            ..usage
        });
        let error =
            sarif_failure_with_request(&refused, "compiler-cancelled", "cancelled").unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.try_publish(), Err(error));
    }

    #[test]
    fn file_uri_text_has_exact_empty_and_one_under_boundaries() {
        let empty = CompilerRequest::new(CompilerProfile::default());
        let uri = file_uri_with_request(&empty, "").unwrap();
        assert!(uri.is_empty());
        assert_eq!(empty.usage(), CompilerUsage::default());
        retire_owned_text(empty.control(), uri).unwrap();
        assert_eq!(empty.usage(), CompilerUsage::default());
        empty.try_publish().unwrap();

        let exact_usage = CompilerUsage {
            work: 4,
            storage: 4,
            ..CompilerUsage::default()
        };
        let exact = request_for(exact_usage);
        let uri = file_uri_with_request(&exact, "x").unwrap();
        assert_eq!(uri, "x");
        assert_eq!(
            exact.usage(),
            CompilerUsage {
                work: 3,
                storage: 4,
                ..CompilerUsage::default()
            }
        );
        retire_owned_text(exact.control(), uri).unwrap();
        assert_eq!(exact.usage(), exact_usage);
        exact.try_publish().unwrap();

        for limits in [
            CompilerUsage {
                work: 2,
                storage: 4,
                ..CompilerUsage::default()
            },
            CompilerUsage {
                work: 3,
                storage: 3,
                ..CompilerUsage::default()
            },
        ] {
            let refused = request_for(limits);
            let error = file_uri_with_request(&refused, "x").unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(
                refused.usage(),
                CompilerUsage {
                    work: 1,
                    ..CompilerUsage::default()
                }
            );
            assert_eq!(refused.try_publish(), Err(error));
        }
    }

    fn recover_after_first_result(
        request: &CompilerRequest,
        boundary: &std::cell::Cell<CompilerUsage>,
    ) -> Result<PreparedReport, CompilerError> {
        let found = diagnostic_with_edit();
        prepare_parts_with_hook(
            request,
            &found,
            SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
            &mut |event| {
                if event == PreparationEvent::Result {
                    boundary.set(request.usage());
                    return Err(CompilerError::Invalidated);
                }
                Ok(())
            },
        )
    }

    #[test]
    fn rule_and_empty_fix_preparation_have_exact_work_boundaries() {
        let plain = CompilerRequest::new(CompilerProfile::default());
        let plain_report =
            owned_sarif_report_with_request(&plain, diagnostic(false), &[("main.wzi", "")])
                .unwrap();
        let plain_usage = plain.usage();
        plain_report.retire_with_request().unwrap();
        plain.try_publish().unwrap();

        let baseline = CompilerRequest::new(CompilerProfile::default());
        let baseline_report =
            owned_sarif_report_with_request(&baseline, diagnostic(true), &[("main.wzi", "")])
                .unwrap();
        let required = baseline.usage();
        assert_eq!(required.work, plain_usage.work + 1);
        assert_eq!(required.storage, plain_usage.storage);
        let rendered = serde_json::to_value(&baseline_report).unwrap();
        assert_eq!(baseline.usage(), required);
        let rule = &rendered["runs"][0]["tool"]["driver"]["rules"][0];
        assert_eq!(rule["shortDescription"]["text"], "`for` cannot walk this.");
        assert_eq!(
            rule["fullDescription"]["text"],
            crate::explain::explain("not-iterable").unwrap()
        );
        assert_eq!(
            rendered["runs"][0]["results"][0]["fixes"],
            serde_json::json!([])
        );
        baseline_report.retire_with_request().unwrap();
        baseline.try_publish().unwrap();

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: required.work,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let exact_report =
            owned_sarif_report_with_request(&exact, diagnostic(true), &[("main.wzi", "")]).unwrap();
        assert_eq!(exact.usage(), required);
        serde_json::to_value(&exact_report).unwrap();
        assert_eq!(exact.usage(), required);
        assert!(exact.cancel_handle().cancel());
        drop(exact_report);
        assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

        let limits = CompilerLimits {
            work: required.work - 1,
            ..CompilerLimits::V1
        };
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let error =
            owned_sarif_report_with_request(&refused, diagnostic(true), &[("main.wzi", "")])
                .err()
                .unwrap();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let stopped = refused.usage();
        assert_eq!(
            owned_sarif_report_with_request(&refused, diagnostic(true), &[("main.wzi", "")],).err(),
            Some(error.clone())
        );
        assert_eq!(refused.usage(), stopped);
        assert_eq!(refused.try_publish(), Err(error));
    }

    #[test]
    fn owned_report_lifecycle_has_exact_one_under_and_cancelled_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let report =
            owned_sarif_report_with_request(&measured, diagnostic(true), &[("main.wzi", "")])
                .unwrap();
        let construction = measured.usage();
        report.retire_with_request().unwrap();
        let complete = measured.usage();
        assert!(complete.work > construction.work);
        assert!(complete.storage > 0);
        measured.try_publish().unwrap();

        let exact = request_for(complete);
        let report =
            owned_sarif_report_with_request(&exact, diagnostic(true), &[("main.wzi", "")]).unwrap();
        assert_eq!(exact.usage(), construction);
        report.retire_with_request().unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = request_for(CompilerUsage {
            work: complete.work - 1,
            ..complete
        });
        let report =
            owned_sarif_report_with_request(&one_under, diagnostic(true), &[("main.wzi", "")])
                .unwrap();
        assert_eq!(one_under.usage(), construction);
        let error = report
            .retire_with_request()
            .expect_err("the final report owner needs one more unit");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage().work, complete.work - 1);
        assert_eq!(one_under.try_publish(), Err(error));

        let no_storage = request_for(CompilerUsage {
            storage: construction.storage - 1,
            ..complete
        });
        let error =
            owned_sarif_report_with_request(&no_storage, diagnostic(true), &[("main.wzi", "")])
                .err()
                .expect("one-under report storage is refused");
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(no_storage.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let report =
            owned_sarif_report_with_request(&cancelled, diagnostic(true), &[("main.wzi", "")])
                .unwrap();
        let before = cancelled.usage();
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(report.retire_with_request(), Err(CompilerError::Cancelled));
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn successful_preparation_retires_temporary_sources_and_positions() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let found = diagnostic_with_edit();
        let boundary = std::cell::Cell::new(CompilerUsage::default());
        let report = prepare_parts_with_hook(
            &request,
            &found,
            SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
            &mut |event| {
                if event == PreparationEvent::Result {
                    boundary.set(request.usage());
                }
                Ok(())
            },
        )
        .unwrap();
        assert!(request.usage().work > boundary.get().work);
        assert!(request.usage().storage > boundary.get().storage);
        request.try_publish().unwrap();
        drop(report);
    }

    #[test]
    fn recoverable_partial_preparation_retires_every_admitted_owner() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let boundary = std::cell::Cell::new(CompilerUsage::default());
        let error = recover_after_first_result(&measured, &boundary)
            .err()
            .expect("the test hook refuses the prepared result");
        assert_eq!(error, CompilerError::Invalidated);
        let boundary = boundary.get();
        let complete = measured.usage();
        assert!(complete.work > boundary.work);
        assert_eq!(complete.storage, boundary.storage);
        measured.try_publish().unwrap();

        let exact = request_for(complete);
        let exact_boundary = std::cell::Cell::new(CompilerUsage::default());
        assert_eq!(
            recover_after_first_result(&exact, &exact_boundary).err(),
            Some(CompilerError::Invalidated)
        );
        assert_eq!(exact_boundary.get(), boundary);
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let refused = request_for(CompilerUsage {
            work: complete.work - 1,
            ..complete
        });
        let refused_boundary = std::cell::Cell::new(CompilerUsage::default());
        let error = recover_after_first_result(&refused, &refused_boundary)
            .err()
            .expect("one-under cleanup is refused");
        assert_eq!(refused_boundary.get(), boundary);
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(refused.usage().work, complete.work - 1);
        assert_eq!(refused.try_publish(), Err(error));
    }

    #[test]
    fn cancellation_after_partial_preparation_does_not_start_retirement_work() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let found = diagnostic_with_edit();
        let boundary = std::cell::Cell::new(CompilerUsage::default());
        let error = prepare_parts_with_hook(
            &request,
            &found,
            SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
            &mut |event| {
                if event == PreparationEvent::Result {
                    boundary.set(request.usage());
                    assert!(request.cancel_handle().cancel());
                    return Err(CompilerError::Cancelled);
                }
                Ok(())
            },
        )
        .err()
        .expect("the test hook cancels preparation");
        assert_eq!(error, CompilerError::Cancelled);
        assert_eq!(request.usage(), boundary.get());
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn panic_after_partial_preparation_unwinds_prepaid_owners() {
        let request = CompilerRequest::new(CompilerProfile::default());
        let found = diagnostic_with_edit();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = prepare_parts_with_hook(
                &request,
                &found,
                SarifSources::BorrowedPairs(&[("main.wzi", "x\n")]),
                &mut |event| {
                    if event == PreparationEvent::Result {
                        panic!("prepared result callback panic");
                    }
                    Ok(())
                },
            );
        }));

        assert!(result.is_err());
        request.poll().unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn first_line_scan_has_exact_and_zero_boundaries() {
        let baseline = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            first_line_with_request(&baseline, "first\nsecond"),
            Ok(Some("first"))
        );
        let usage = CompilerUsage {
            work: 6,
            ..CompilerUsage::default()
        };
        assert_eq!(baseline.usage(), usage);

        let exact = CompilerRequest::new(
            CompilerLimits {
                work: usage.work,
                storage: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(
            first_line_with_request(&exact, "first\nsecond"),
            Ok(Some("first"))
        );
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let limits = CompilerLimits {
            work: usage.work - 1,
            storage: 0,
            ..CompilerLimits::V1
        };
        let refused = CompilerRequest::new(limits.validate().unwrap());
        let error = first_line_with_request(&refused, "first\nsecond")
            .err()
            .unwrap();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        let stopped = refused.usage();
        assert_eq!(
            first_line_with_request(&refused, "first\nsecond").err(),
            Some(error.clone())
        );
        assert_eq!(refused.usage(), stopped);
        assert_eq!(refused.try_publish(), Err(error));

        let zero = CompilerRequest::new(
            CompilerLimits {
                work: 0,
                storage: 0,
                ..CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(first_line_with_request(&zero, ""), Ok(None));
        assert_eq!(zero.usage(), CompilerUsage::default());
        zero.try_publish().unwrap();
    }
}
