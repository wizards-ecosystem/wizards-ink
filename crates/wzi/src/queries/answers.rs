use std::fmt;

use wizc::api::{
    AuthorityTransition, DefinitionHash, DiffCertificate, FileDiagnostic, FnEffects, HoleAt,
    HoleContext, Hover, InterfaceDiff, Location, OwnedSarifReport, PrefixTypability,
    PublicInterface, RetireWithRequest, Symbol, WorkspaceChange,
};
use wizc::compiler_control::{CompilerError, CompilerRequest};
use wizc::diagnostics::Diagnostic;

use crate::compiler::retire_scalar_owner;

pub(crate) const SUSPENSION_NOTE: &str = "Inferred suspension describes parking, where pending cancellation is also delivered. Fuel checks at call entries and loop back-edges can yield or deliver cancellation without it, and this summary does not bound synchronous host-callback duration.";

#[derive(Clone, PartialEq, Eq, Debug)]
pub(crate) enum QueryError {
    Request(String),
    Compiler(CompilerError),
}

impl From<CompilerError> for QueryError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl fmt::Display for QueryError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Request(message) => formatter.write_str(message),
            Self::Compiler(error) => error.fmt(formatter),
        }
    }
}

impl std::error::Error for QueryError {}

impl serde::Serialize for QueryError {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Request(message) => serializer.serialize_str(message),
            Self::Compiler(CompilerError::Load(error)) => serializer.serialize_str(&error.message),
            Self::Compiler(error) => serde::Serialize::serialize(error, serializer),
        }
    }
}

impl RetireWithRequest for QueryError {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        match self {
            Self::Request(message) => message.retire_with_request(request),
            Self::Compiler(CompilerError::Load(error)) => match request.poll() {
                Ok(()) => error.retire_with_request(request),
                Err(sticky) => {
                    drop(error);
                    Err(sticky)
                }
            },
            Self::Compiler(error) => {
                drop(error);
                match request.poll() {
                    Err(error) => Err(error),
                    Ok(()) => Err(request.fail(CompilerError::Invalidated)),
                }
            }
        }
    }
}

pub(crate) enum QueryAnswer<'request> {
    Files {
        files: Vec<String>,
        workspace: Option<String>,
    },
    Edited,
    Closed,
    Diagnostics(Vec<FileDiagnostic>),
    TypeAt(Option<String>),
    ExpectedType(Option<String>),
    AllowedEffects(Option<Vec<String>>),
    Symbols(Vec<Symbol>),
    Hover(Option<Hover>),
    Definition(Option<Location>),
    Rename(WorkspaceChange),
    Holes(Vec<HoleAt>),
    Fits(Option<HoleAt>),
    ContextFor(Option<HoleContext>),
    PrefixTypability(Option<PrefixTypability>),
    Effects(Vec<FnEffects>),
    Capabilities(wizc::authority::Manifest),
    AuthorityTransition(Box<AuthorityTransition>),
    PublicInterface(PublicInterface),
    InterfaceDiff(InterfaceDiff),
    DiffCertificate(DiffCertificate),
    DefHashes(Vec<DefinitionHash>),
    Formatted(String),
    FormatDiagnostics(Vec<Diagnostic>),
    Explain {
        code: String,
        explanation: Option<&'static str>,
    },
    Explained(Vec<&'static str>),
    Sarif(OwnedSarifReport<'request>),
}

#[cfg(test)]
impl QueryAnswer<'_> {
    pub(crate) fn to_value(&self) -> serde_json::Value {
        serde_json::to_value(self).expect("compiler query answer serializes")
    }
}

impl QueryAnswer<'_> {
    fn retire_with_request(self, request: &CompilerRequest) -> Result<(), CompilerError> {
        match self {
            Self::Files { files, workspace } => {
                files.retire_with_request(request)?;
                workspace.retire_with_request(request)
            }
            Self::Edited | Self::Closed => request.poll(),
            Self::Diagnostics(found) => found.retire_with_request(request),
            Self::TypeAt(value) | Self::ExpectedType(value) => value.retire_with_request(request),
            Self::AllowedEffects(effects) => effects.retire_with_request(request),
            Self::Symbols(symbols) => symbols.retire_with_request(request),
            Self::Hover(hover) => hover.retire_with_request(request),
            Self::Definition(location) => location.retire_with_request(request),
            Self::Rename(change) => change.retire_with_request(request),
            Self::Holes(holes) => holes.retire_with_request(request),
            Self::Fits(hole) => hole.retire_with_request(request),
            Self::ContextFor(context) => context.retire_with_request(request),
            Self::PrefixTypability(answer) => answer.retire_with_request(request),
            Self::Effects(effects) => effects.retire_with_request(request),
            Self::Capabilities(manifest) => manifest.retire_with_request(request),
            Self::AuthorityTransition(transition) => transition.retire_with_request(request),
            Self::PublicInterface(interface) => interface.retire_with_request(request),
            Self::InterfaceDiff(diff) => diff.retire_with_request(request),
            Self::DiffCertificate(certificate) => certificate.retire_with_request(request),
            Self::DefHashes(hashes) => hashes.retire_with_request(request),
            Self::Formatted(text) => text.retire_with_request(request),
            Self::FormatDiagnostics(diagnostics) => diagnostics.retire_with_request(request),
            Self::Explain {
                code,
                explanation: _,
            } => {
                retire_scalar_owner(request)?;
                code.retire_with_request(request)
            }
            Self::Explained(codes) => codes.retire_with_request(request),
            Self::Sarif(report) => report.retire(),
        }
    }
}

impl serde::Serialize for QueryAnswer<'_> {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::Files { files, workspace } => FilesAnswer {
                files,
                workspace: workspace.as_deref(),
            }
            .serialize(serializer),
            Self::Edited => EditedAnswer { ok: true }.serialize(serializer),
            Self::Closed => ClosedAnswer { closed: true }.serialize(serializer),
            Self::Diagnostics(found) => found.serialize(serializer),
            Self::TypeAt(ty) => TypeAnswer { ty }.serialize(serializer),
            Self::ExpectedType(expected_type) => {
                ExpectedTypeAnswer { expected_type }.serialize(serializer)
            }
            Self::AllowedEffects(allowed_effects) => {
                AllowedEffectsAnswer { allowed_effects }.serialize(serializer)
            }
            Self::Symbols(symbols) => symbols.serialize(serializer),
            Self::Hover(hover) => hover.serialize(serializer),
            Self::Definition(definition) => definition.serialize(serializer),
            Self::Rename(change) => change.serialize(serializer),
            Self::Holes(holes) => holes.serialize(serializer),
            Self::Fits(hole) => hole.serialize(serializer),
            Self::ContextFor(context) => context.serialize(serializer),
            Self::PrefixTypability(answer) => answer.serialize(serializer),
            Self::Effects(effects) => effects.serialize(serializer),
            Self::Capabilities(manifest) => manifest.serialize(serializer),
            Self::AuthorityTransition(transition) => transition.serialize(serializer),
            Self::PublicInterface(interface) => interface.serialize(serializer),
            Self::InterfaceDiff(diff) => diff.serialize(serializer),
            Self::DiffCertificate(certificate) => certificate.serialize(serializer),
            Self::DefHashes(hashes) => hashes.serialize(serializer),
            Self::Formatted(text) => FormattedAnswer { text }.serialize(serializer),
            Self::FormatDiagnostics(diagnostics) => {
                FormatDiagnosticsAnswer { diagnostics }.serialize(serializer)
            }
            Self::Explain { code, explanation } => ExplainAnswer {
                code,
                explanation: *explanation,
            }
            .serialize(serializer),
            Self::Explained(codes) => codes.serialize(serializer),
            Self::Sarif(report) => report.serialize(serializer),
        }
    }
}

#[derive(serde::Serialize)]
struct FilesAnswer<'files> {
    files: &'files [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<&'files str>,
}

#[derive(serde::Serialize)]
struct EditedAnswer {
    ok: bool,
}

#[derive(serde::Serialize)]
struct ClosedAnswer {
    closed: bool,
}

#[derive(serde::Serialize)]
struct TypeAnswer<'ty> {
    #[serde(rename = "type")]
    ty: &'ty Option<String>,
}

#[derive(serde::Serialize)]
struct ExpectedTypeAnswer<'expected_type> {
    expected_type: &'expected_type Option<String>,
}

#[derive(serde::Serialize)]
struct AllowedEffectsAnswer<'allowed_effects> {
    allowed_effects: &'allowed_effects Option<Vec<String>>,
}

#[derive(serde::Serialize)]
struct FormattedAnswer<'text> {
    text: &'text str,
}

#[derive(serde::Serialize)]
struct FormatDiagnosticsAnswer<'diagnostics> {
    diagnostics: &'diagnostics [Diagnostic],
}

#[derive(serde::Serialize)]
struct ExplainAnswer<'code> {
    code: &'code str,
    explanation: Option<&'static str>,
}

pub(crate) fn prepare_query_answer<'request, R>(
    request: &'request CompilerRequest,
    answer: QueryAnswer<'request>,
    prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
) -> Result<R, QueryError> {
    let response = request.run_external_callback(|| prepare(&answer));
    answer.retire_with_request(request)?;
    response
}

pub(crate) fn prepare_query_error<R>(
    request: &CompilerRequest,
    error: QueryError,
    prepare: impl FnOnce(&QueryError) -> Result<R, QueryError>,
) -> Result<R, QueryError> {
    let response = request.run_external_callback(|| prepare(&error));
    error.retire_with_request(request)?;
    response
}

pub(crate) fn publish_when_prepared<R>(
    request: &CompilerRequest,
    prepared: Result<R, QueryError>,
) -> Result<R, QueryError> {
    let prepared = prepared?;
    request.try_publish()?;
    Ok(prepared)
}

pub(crate) fn prepare_json<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    value: &T,
) -> Result<String, CompilerError> {
    let mut answer = request.answer()?;
    answer.push_json(value)?;
    answer.finish()
}

pub(crate) fn rename_query_error(
    request: &CompilerRequest,
    error: wizc::api::RenameError,
) -> QueryError {
    match error {
        wizc::api::RenameError::Rejected(failure) => {
            let replacement = request_error(
                request,
                format_args!("{}: {}", failure.code, failure.message),
            );
            match failure.retire_with_request(request) {
                Ok(()) => replacement,
                Err(error) => QueryError::Compiler(error),
            }
        }
        wizc::api::RenameError::Compiler(error) => QueryError::Compiler(error),
    }
}

pub(crate) fn request_error(
    request: &CompilerRequest,
    arguments: fmt::Arguments<'_>,
) -> QueryError {
    match request.format_temporary_text(arguments) {
        Ok(message) => QueryError::Request(message),
        Err(error) => QueryError::Compiler(error),
    }
}
