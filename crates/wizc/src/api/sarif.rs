use crate::compiler_control::materialize::{
    Budget, OwnedText, admit_aggregate_owner, admit_collection_shell, reserve_vec,
    retire_aggregate_owner, retire_collection, retire_owned_text, text_eq,
};
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::project::{self, ModuleData};

use super::retirement::RetireWithRequest;
use super::{At, FileDiagnostic, SourcePositions};

/// A metered SARIF 2.1.0 report that serializes without an intermediate JSON tree.
#[must_use = "retire the SARIF report before publishing its compiler request"]
#[derive(Debug)]
pub struct SarifReport<'source, 'request> {
    request: &'request CompilerRequest,
    diagnostics: &'source [FileDiagnostic],
    rules: Vec<PreparedRule>,
    files: Vec<PreparedFile>,
    results: Vec<PreparedResult>,
}

impl SarifReport<'_, '_> {
    /// Retires this report through the request that prepared it.
    pub fn retire_with_request(self) -> Result<(), CompilerError> {
        let Self {
            request,
            diagnostics: _,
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

impl serde::Serialize for SarifReport<'_, '_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        report_view(self.diagnostics, &self.rules, &self.files, &self.results).serialize(serializer)
    }
}

/// An owned metered SARIF report for a response that outlives query assembly.
#[doc(hidden)]
#[must_use = "retire the owned SARIF report before publishing its compiler request"]
#[derive(Debug)]
pub struct OwnedSarifReport<'request> {
    request: &'request CompilerRequest,
    diagnostics: Vec<FileDiagnostic>,
    rules: Vec<PreparedRule>,
    files: Vec<PreparedFile>,
    results: Vec<PreparedResult>,
}

impl OwnedSarifReport<'_> {
    #[doc(hidden)]
    pub fn retire_with_request(self) -> Result<(), CompilerError> {
        let Self {
            request,
            diagnostics,
            rules,
            files,
            results,
        } = self;
        diagnostics.retire_with_request(request)?;
        retire_prepared_rules(request.control(), rules)?;
        retire_prepared_files(request.control(), files)?;
        retire_prepared_results(request.control(), results)?;
        retire_aggregate_owner(request.control())
    }
}

impl serde::Serialize for OwnedSarifReport<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        report_view(&self.diagnostics, &self.rules, &self.files, &self.results)
            .serialize(serializer)
    }
}

impl RetireWithRequest for OwnedSarifReport<'_> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        if !std::ptr::eq(self.request, request) {
            return Err(self.request.fail(CompilerError::Invalidated));
        }
        Self::retire_with_request(self)
    }
}

#[derive(Clone, Copy)]
enum SarifSources<'source> {
    OwnedPairs(&'source [(String, String)]),
    BorrowedPairs(&'source [(&'source str, &'source str)]),
    Modules(&'source [ModuleData]),
}

impl<'source> SarifSources<'source> {
    fn prepare(
        self,
        prepared: &mut Preparation<'source, '_>,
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

struct PreparedSource<'source> {
    key: String,
    source: &'source str,
}

struct WorkingFile<'request> {
    key: String,
    uri: String,
    positions: SourcePositions<'request>,
}

#[derive(Debug)]
struct PreparedFile {
    uri: String,
}

#[derive(Debug)]
struct PreparedResult {
    file: usize,
    fixes: Vec<PreparedFix>,
}

#[derive(Debug)]
struct PreparedFix {
    index: usize,
    regions: Vec<SarifRegion>,
}

#[derive(Debug)]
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

impl PreparedReport {
    fn into_borrowed<'source, 'request>(
        self,
        request: &'request CompilerRequest,
        diagnostics: &'source [FileDiagnostic],
    ) -> Result<SarifReport<'source, 'request>, CompilerError> {
        admit_aggregate_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(SarifReport {
            request,
            diagnostics,
            rules: self.rules,
            files: self.files,
            results: self.results,
        })
    }

    fn into_owned(
        self,
        request: &CompilerRequest,
        diagnostics: Vec<FileDiagnostic>,
    ) -> Result<OwnedSarifReport<'_>, CompilerError> {
        admit_aggregate_owner(request.control())?;
        retire_aggregate_owner(request.control())?;
        Ok(OwnedSarifReport {
            request,
            diagnostics,
            rules: self.rules,
            files: self.files,
            results: self.results,
        })
    }
}

struct Preparation<'source, 'request> {
    request: &'request CompilerRequest,
    sources: OwnedVec<PreparedSource<'source>>,
    rules: OwnedVec<PreparedRule>,
    files: OwnedVec<WorkingFile<'request>>,
    results: OwnedVec<PreparedResult>,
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

struct OwnedVec<T> {
    values: Vec<T>,
    capacity: u64,
}

impl<T> OwnedVec<T> {
    fn new(budget: &dyn Budget) -> Result<Self, CompilerError> {
        admit_collection_shell(budget)?;
        Ok(Self {
            values: Vec::new(),
            capacity: 0,
        })
    }

    fn reserve_slot(&mut self, budget: &dyn Budget) -> Result<(), CompilerError> {
        let required = self
            .values
            .len()
            .checked_add(1)
            .ok_or_else(|| budget.overflow_error())?;
        budget.work(1)?;
        reserve_vec(budget, &mut self.values, &mut self.capacity, required)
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

#[derive(serde::Serialize)]
struct SarifLog<'runs> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    runs: [SarifRun<'runs>; 1],
    version: &'static str,
}

#[derive(serde::Serialize)]
struct SarifRun<'results> {
    results: SarifResults<'results>,
    tool: SarifTool<'results>,
}

#[derive(serde::Serialize)]
struct SarifTool<'driver> {
    driver: SarifDriver<'driver>,
}

#[derive(serde::Serialize)]
struct SarifDriver<'rules> {
    #[serde(rename = "informationUri")]
    information_uri: &'static str,
    name: &'static str,
    rules: SarifRules<'rules>,
    version: &'static str,
}

struct SarifRules<'prepared_rule>(&'prepared_rule [PreparedRule]);

impl serde::Serialize for SarifRules<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;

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

#[derive(serde::Serialize)]
struct SarifRule<'full_description> {
    #[serde(rename = "fullDescription", skip_serializing_if = "Option::is_none")]
    full_description: Option<SarifText<'full_description>>,
    id: &'full_description str,
    name: &'full_description str,
    #[serde(rename = "shortDescription")]
    short_description: SarifText<'full_description>,
}

#[derive(serde::Serialize)]
struct SarifText<'text> {
    text: &'text str,
}

#[derive(Clone, Copy)]
struct SarifResults<'diagnostics> {
    diagnostics: &'diagnostics [FileDiagnostic],
    files: &'diagnostics [PreparedFile],
    prepared: &'diagnostics [PreparedResult],
}

impl serde::Serialize for SarifResults<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;

        let mut results = serializer.serialize_seq(Some(self.diagnostics.len()))?;
        for (entry, prepared) in self.diagnostics.iter().zip(self.prepared) {
            results.serialize_element(&SarifResult {
                entry,
                file: &self.files[prepared.file],
                prepared,
            })?;
        }
        results.end()
    }
}

struct SarifResult<'entry> {
    entry: &'entry FileDiagnostic,
    file: &'entry PreparedFile,
    prepared: &'entry PreparedResult,
}

impl serde::Serialize for SarifResult<'_> {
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

#[derive(serde::Serialize)]
struct SarifResultFields<'fixes> {
    fixes: SarifFixes<'fixes>,
    level: &'static str,
    locations: [SarifLocation<'fixes>; 1],
    message: SarifText<'fixes>,
    #[serde(rename = "ruleId")]
    rule_id: &'fixes str,
}

#[derive(serde::Serialize)]
struct SarifLocation<'physical_location> {
    #[serde(rename = "physicalLocation")]
    physical_location: SarifPhysicalLocation<'physical_location>,
}

#[derive(serde::Serialize)]
struct SarifPhysicalLocation<'artifact_location> {
    #[serde(rename = "artifactLocation")]
    artifact_location: SarifArtifactLocation<'artifact_location>,
    region: SarifRegion,
}

#[derive(serde::Serialize)]
struct SarifArtifactLocation<'uri> {
    uri: &'uri str,
}

#[derive(Clone, Copy, Debug, serde::Serialize)]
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

#[derive(Clone, Copy)]
struct SarifFixes<'fixits> {
    fixits: &'fixits [crate::diagnostics::FixIt],
    prepared: &'fixits [PreparedFix],
    uri: &'fixits str,
}

impl serde::Serialize for SarifFixes<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;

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

struct SarifFix<'message> {
    message: &'message str,
    edits: &'message [crate::diagnostics::TextEdit],
    regions: &'message [SarifRegion],
    uri: &'message str,
}

impl serde::Serialize for SarifFix<'_> {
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

#[derive(serde::Serialize)]
struct SarifFixFields<'artifact_changes> {
    #[serde(rename = "artifactChanges")]
    artifact_changes: [SarifArtifactChange<'artifact_changes>; 1],
    description: SarifText<'artifact_changes>,
}

#[derive(serde::Serialize)]
struct SarifArtifactChange<'artifact_location> {
    #[serde(rename = "artifactLocation")]
    artifact_location: SarifArtifactLocation<'artifact_location>,
    replacements: SarifReplacements<'artifact_location>,
}

#[derive(Clone, Copy)]
struct SarifReplacements<'edits> {
    edits: &'edits [crate::diagnostics::TextEdit],
    regions: &'edits [SarifRegion],
}

impl serde::Serialize for SarifReplacements<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeSeq;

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

#[derive(serde::Serialize)]
struct SarifReplacement<'inserted_content> {
    #[serde(rename = "deletedRegion")]
    deleted_region: SarifRegion,
    #[serde(rename = "insertedContent")]
    inserted_content: SarifText<'inserted_content>,
}

#[derive(serde::Serialize)]
struct SarifFailureLog<'runs> {
    #[serde(rename = "$schema")]
    schema: &'static str,
    runs: [SarifFailureRun<'runs>; 1],
    version: &'static str,
}

#[derive(serde::Serialize)]
struct SarifFailureRun<'invocations> {
    invocations: [SarifInvocation<'invocations>; 1],
    results: [(); 0],
    tool: SarifTool<'static>,
}

#[derive(serde::Serialize)]
struct SarifInvocation<'notifications> {
    #[serde(rename = "executionSuccessful")]
    execution_successful: bool,
    #[serde(rename = "toolExecutionNotifications")]
    tool_execution_notifications: [SarifNotification<'notifications>; 1],
}

#[derive(serde::Serialize)]
struct SarifNotification<'descriptor> {
    descriptor: SarifDescriptor<'descriptor>,
    level: &'static str,
    message: SarifText<'descriptor>,
}

#[derive(serde::Serialize)]
struct SarifDescriptor<'id> {
    id: &'id str,
}

/// Diagnostics as SARIF 2.1.0, for code scanning and CI interop.
pub fn sarif(
    diagnostics: &[FileDiagnostic],
    sources: &[(String, String)],
) -> Result<String, CompilerError> {
    super::publish_unbounded(|request| sarif_with_request(request, diagnostics, sources))
}

/// Prepares diagnostics as SARIF under the operation that will publish them.
pub fn sarif_report_with_request<'source, 'request>(
    request: &'request CompilerRequest,
    diagnostics: &'source [FileDiagnostic],
    modules: &'source [ModuleData],
) -> Result<SarifReport<'source, 'request>, CompilerError> {
    prepare_report(request, diagnostics, SarifSources::Modules(modules))
}

/// Prepares an owned report for a streaming protocol response.
#[doc(hidden)]
pub fn owned_sarif_report_with_request<'request>(
    request: &'request CompilerRequest,
    diagnostics: Vec<FileDiagnostic>,
    sources: &[(&str, &str)],
) -> Result<OwnedSarifReport<'request>, CompilerError> {
    let prepared = prepare_parts(request, &diagnostics, SarifSources::BorrowedPairs(sources))?;
    prepared.into_owned(request, diagnostics)
}

/// A failure to run at all, as an unsuccessful SARIF invocation with a notification saying why.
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

fn retire_prepared_rules(
    budget: &dyn Budget,
    rules: Vec<PreparedRule>,
) -> Result<(), CompilerError> {
    retire_collection(budget, rules.into_iter(), true, |budget, _rule| {
        retire_aggregate_owner(budget)
    })
}

fn retire_prepared_files(
    budget: &dyn Budget,
    files: Vec<PreparedFile>,
) -> Result<(), CompilerError> {
    retire_collection(budget, files.into_iter(), true, |budget, file| {
        retire_aggregate_owner(budget)?;
        retire_owned_text(budget, file.uri)
    })
}

fn retire_prepared_results(
    budget: &dyn Budget,
    results: Vec<PreparedResult>,
) -> Result<(), CompilerError> {
    retire_collection(budget, results.into_iter(), true, |budget, result| {
        retire_aggregate_owner(budget)?;
        retire_fixes(budget, result.fixes)
    })
}

fn report_view<'diagnostics>(
    diagnostics: &'diagnostics [FileDiagnostic],
    rules: &'diagnostics [PreparedRule],
    files: &'diagnostics [PreparedFile],
    results: &'diagnostics [PreparedResult],
) -> SarifLog<'diagnostics> {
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
                diagnostics,
                files,
                prepared: results,
            },
        }],
    }
}

fn file_uri_with_request(request: &CompilerRequest, path: &str) -> Result<String, CompilerError> {
    let meter = request.control();
    let mut uri = OwnedText::default();
    if path.starts_with("file://") {
        uri.append(meter, path)?;
        return Ok(uri.into_inner());
    }
    let mut relative_head = false;
    let path = if let Some(unc) = path.strip_prefix(r"\\?\UNC\") {
        uri.append(meter, "file:////")?;
        unc
    } else {
        let path = path.strip_prefix(r"\\?\").unwrap_or(path);
        let bytes = path.as_bytes();
        if path.starts_with(['/', '\\']) {
            uri.append(meter, "file://")?;
        } else if bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && matches!(bytes[2], b'/' | b'\\')
        {
            uri.append(meter, "file:///")?;
        } else {
            relative_head = true;
        }
        path
    };
    for character in path.chars() {
        meter.work(1)?;
        match character {
            '\\' | '/' => {
                relative_head = false;
                uri.append(meter, "/")?;
            }
            ':' if relative_head => uri.append(meter, "%3A")?,
            'A'..='Z' | 'a'..='z' | '0'..='9' | '-' | '.' | '_' | '~' | ':' => {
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

fn retire_sources(
    budget: &dyn Budget,
    sources: OwnedVec<PreparedSource<'_>>,
) -> Result<(), CompilerError> {
    retire_collection(
        budget,
        sources.values.into_iter(),
        true,
        |budget, source| {
            retire_aggregate_owner(budget)?;
            retire_owned_text(budget, source.key)
        },
    )
}

fn finish_files<'request>(
    request: &'request CompilerRequest,
    files: OwnedVec<WorkingFile<'request>>,
) -> Result<OwnedVec<PreparedFile>, CompilerError> {
    let meter = request.control();
    let mut prepared = OwnedVec::new(meter)?;
    retire_collection(meter, files.values.into_iter(), true, |budget, file| {
        prepared.reserve_slot(budget)?;
        admit_aggregate_owner(budget)?;
        retire_aggregate_owner(budget)?;
        let WorkingFile {
            key,
            uri,
            positions,
        } = file;
        positions.retire_with_request(request)?;
        retire_owned_text(budget, key)?;
        prepared.push_reserved(PreparedFile { uri });
        Ok(())
    })?;
    Ok(prepared)
}

fn retire_rules(budget: &dyn Budget, rules: OwnedVec<PreparedRule>) -> Result<(), CompilerError> {
    retire_prepared_rules(budget, rules.values)
}

fn retire_working_files(
    request: &CompilerRequest,
    files: OwnedVec<WorkingFile<'_>>,
) -> Result<(), CompilerError> {
    let meter = request.control();
    retire_collection(meter, files.values.into_iter(), true, |budget, file| {
        retire_aggregate_owner(budget)?;
        let WorkingFile {
            key,
            uri,
            positions,
        } = file;
        positions.retire_with_request(request)?;
        retire_owned_text(budget, key)?;
        retire_owned_text(budget, uri)
    })
}

fn retire_results(
    budget: &dyn Budget,
    results: OwnedVec<PreparedResult>,
) -> Result<(), CompilerError> {
    retire_prepared_results(budget, results.values)
}

fn sarif_region(start: At, end: At) -> SarifRegion {
    SarifRegion {
        start_line: start.line + 1,
        start_column: start.column + 1,
        end_line: end.line + 1,
        end_column: end.column + 1,
    }
}

fn sarif_with_request(
    request: &CompilerRequest,
    diagnostics: &[FileDiagnostic],
    sources: &[(String, String)],
) -> Result<String, CompilerError> {
    let report = prepare_report(request, diagnostics, SarifSources::OwnedPairs(sources))?;
    let mut answer = request.answer()?;
    answer.push_json_pretty(&report)?;
    let rendered = answer.finish()?;
    report.retire_with_request()?;
    Ok(rendered)
}

fn prepare_report<'source, 'request>(
    request: &'request CompilerRequest,
    diagnostics: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
) -> Result<SarifReport<'source, 'request>, CompilerError> {
    let prepared = prepare_parts(request, diagnostics, sources)?;
    prepared.into_borrowed(request, diagnostics)
}

fn prepare_parts<'source>(
    request: &CompilerRequest,
    diagnostics: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
) -> Result<PreparedReport, CompilerError> {
    prepare_parts_with_hook(request, diagnostics, sources, &mut |_| Ok(()))
}

fn retire_fixes(budget: &dyn Budget, fixes: Vec<PreparedFix>) -> Result<(), CompilerError> {
    retire_collection(budget, fixes.into_iter(), true, |budget, fix| {
        retire_aggregate_owner(budget)?;
        retire_regions(budget, fix.regions)
    })
}

fn prepare_parts_with_hook<'source>(
    request: &CompilerRequest,
    diagnostics: &'source [FileDiagnostic],
    sources: SarifSources<'source>,
    after: &mut dyn FnMut(PreparationEvent) -> Result<(), CompilerError>,
) -> Result<PreparedReport, CompilerError> {
    let mut prepared = Preparation::new(request)?;
    let result = (|| {
        sources.prepare(&mut prepared, after)?;
        for entry in diagnostics {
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

fn retire_regions(budget: &dyn Budget, regions: Vec<SarifRegion>) -> Result<(), CompilerError> {
    retire_collection(budget, regions.into_iter(), true, |budget, _| {
        retire_aggregate_owner(budget)
    })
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

#[cfg(test)]
mod tests;
