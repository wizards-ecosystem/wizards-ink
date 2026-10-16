//! The compiler-question catalogue shared by the plain service and MCP.
//!
//! The CLI, JSON-RPC service, LSP server, and MCP server are thin clients of one
//! compiler query engine ([docs/design/compiler-architecture.md]). The service
//! and MCP literally share this catalogue. LSP maps the editor operations it
//! supports through [`Service`], rather than exposing every catalogue entry.
//!
//! Catalogued `members` answers with a list, so "no member access" and "no
//! candidates" both answer `[]`; LSP keeps that distinction through the typed
//! compiler query. Widening the wire answer is an [ADR-0110] schema change.

#[cfg(test)]
use std::collections::HashSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
#[cfg(test)]
use serde_json::json;
use wizc::api::{
    At, AuthorityTransition, FileDiagnostic, FnEffects, HoleAt, HoleContext, Hover, Location,
    OwnedSarifReport, PrefixTypability, ProgramView, RetainedInputUsage, RetireWithRequest,
    Session, SourcePositions, Symbol, WorkspaceChange,
};
#[cfg(test)]
use wizc::compiler_control::CompilerProfile;
use wizc::compiler_control::{CompilerError, CompilerRequest};
use wizc::diagnostics::Diagnostic;

use crate::compiler::{admit_scalar_collection_owner, admit_scalar_owner, retire_scalar_owner};

#[path = "queries/edit.rs"]
mod edit;
use edit::BufferChange;

pub(crate) const SUSPENSION_NOTE: &str = "Inferred suspension describes parking, where pending cancellation is also delivered. Fuel checks at call entries and loop back-edges can yield or deliver cancellation without it, and this summary does not bound synchronous host-callback duration.";

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QueryError {
    Request(String),
    Compiler(CompilerError),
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
    Formatted(String),
    FormatDiagnostics(Vec<Diagnostic>),
    Explain {
        code: String,
        explanation: Option<&'static str>,
    },
    Explained(Vec<&'static str>),
    Sarif(OwnedSarifReport<'request>),
}

impl Serialize for QueryAnswer<'_> {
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

#[cfg(test)]
impl QueryAnswer<'_> {
    pub(crate) fn to_value(&self) -> Value {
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
            Self::Sarif(report) => report.retire_with_request(),
        }
    }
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

#[derive(Serialize)]
struct FilesAnswer<'a> {
    files: &'a [String],
    #[serde(skip_serializing_if = "Option::is_none")]
    workspace: Option<&'a str>,
}

#[derive(Serialize)]
struct EditedAnswer {
    ok: bool,
}

#[derive(Serialize)]
struct ClosedAnswer {
    closed: bool,
}

#[derive(Serialize)]
struct TypeAnswer<'a> {
    #[serde(rename = "type")]
    ty: &'a Option<String>,
}

#[derive(Serialize)]
struct ExpectedTypeAnswer<'a> {
    expected_type: &'a Option<String>,
}

#[derive(Serialize)]
struct AllowedEffectsAnswer<'a> {
    allowed_effects: &'a Option<Vec<String>>,
}

#[derive(Serialize)]
struct FormattedAnswer<'a> {
    text: &'a str,
}

#[derive(Serialize)]
struct FormatDiagnosticsAnswer<'a> {
    diagnostics: &'a [Diagnostic],
}

#[derive(Serialize)]
struct ExplainAnswer<'a> {
    code: &'a str,
    explanation: Option<&'static str>,
}

impl From<CompilerError> for QueryError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
    }
}

impl QueryError {
    pub(crate) fn retire_with_request(
        self,
        request: &CompilerRequest,
    ) -> Result<(), CompilerError> {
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

pub(crate) fn request_error(
    request: &CompilerRequest,
    arguments: fmt::Arguments<'_>,
) -> QueryError {
    match request.format_temporary_text(arguments) {
        Ok(message) => QueryError::Request(message),
        Err(error) => QueryError::Compiler(error),
    }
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

#[cfg(test)]
pub(crate) fn publish_prepared_query<T>(
    request: &CompilerRequest,
    result: Result<T, QueryError>,
) -> Result<T, QueryError> {
    match result {
        Ok(value) => Ok(value),
        Err(error @ QueryError::Request(_)) => {
            request.try_publish()?;
            Err(error)
        }
        Err(error @ QueryError::Compiler(_)) => match request.poll() {
            Ok(()) => {
                request.try_publish()?;
                Err(error)
            }
            Err(sticky) => Err(QueryError::Compiler(sticky)),
        },
    }
}

impl std::fmt::Display for QueryError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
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

/// A workspace: one session per program the client has opened. An editor has
/// several files open at once, and opening the second must not blind the
/// server to the first.
pub struct Service {
    programs: Vec<OpenProgram>,
    buffers: Vec<(String, String)>,
    /// The one most recently opened or edited, for queries with no file.
    current: Option<usize>,
    /// The directory every opened file must be under, when the client is not
    /// the one who chose the files. `None` answers about any path it is given.
    root: Option<Arc<wizc::project::ConfinedSourceRoot>>,
    limits: ServiceLimits,
}

#[derive(Clone, Copy)]
struct ServiceLimits {
    programs: u64,
    program_modules: u64,
    program_text_bytes: u64,
    buffers: u64,
    buffer_text_bytes: u64,
}

impl ServiceLimits {
    const V1: Self = Self {
        programs: 128,
        program_modules: 4_096,
        program_text_bytes: 256 * 1_048_576,
        buffers: 4_096,
        buffer_text_bytes: 256 * 1_048_576,
    };

    fn admit(
        self,
        request: &CompilerRequest,
        programs: impl IntoIterator<Item = Result<RetainedInputUsage, CompilerError>>,
        target_text_bytes: u64,
        buffers: &[(String, String)],
    ) -> Result<(), QueryError> {
        let usage = ResidentUsage::measure(request, programs, target_text_bytes, buffers)?;
        for (name, used, limit) in [
            ("program targets", usage.programs, self.programs),
            (
                "program modules",
                usage.program_modules,
                self.program_modules,
            ),
            (
                "program text bytes",
                usage.program_text_bytes,
                self.program_text_bytes,
            ),
            ("buffers", usage.buffers, self.buffers),
            (
                "buffer text bytes",
                usage.buffer_text_bytes,
                self.buffer_text_bytes,
            ),
        ] {
            request.work(1)?;
            if used > limit {
                return Err(request_error(
                    request,
                    format_args!(
                        "resident service state exceeds the {limit} {name} limit; close a document or restart the service"
                    ),
                ));
            }
        }
        Ok(())
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct ResidentUsage {
    programs: u64,
    program_modules: u64,
    program_text_bytes: u64,
    buffers: u64,
    buffer_text_bytes: u64,
}

impl ResidentUsage {
    fn measure(
        request: &CompilerRequest,
        programs: impl IntoIterator<Item = Result<RetainedInputUsage, CompilerError>>,
        target_text_bytes: u64,
        buffers: &[(String, String)],
    ) -> Result<Self, CompilerError> {
        let mut usage = Self::default();
        for program in programs {
            request.work(1)?;
            let program = program?;
            usage.programs = checked_resident_add(request, usage.programs, 1)?;
            usage.program_modules =
                checked_resident_add(request, usage.program_modules, program.module_occurrences)?;
            usage.program_text_bytes =
                checked_resident_add(request, usage.program_text_bytes, program.text_bytes)?;
        }
        usage.program_text_bytes =
            checked_resident_add(request, usage.program_text_bytes, target_text_bytes)?;
        for (file, source) in buffers {
            request.work(1)?;
            usage.buffers = checked_resident_add(request, usage.buffers, 1)?;
            for text in [file, source] {
                request.work(1)?;
                usage.buffer_text_bytes = checked_resident_add(
                    request,
                    usage.buffer_text_bytes,
                    resident_text_bytes(request, text)?,
                )?;
            }
        }
        request.poll()?;
        Ok(usage)
    }
}

fn resident_text_bytes(request: &CompilerRequest, text: &str) -> Result<u64, CompilerError> {
    u64::try_from(text.len()).map_err(|_| request.fail(CompilerError::AllocationFailed))
}

fn checked_resident_add(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn resident_target_text_bytes<'a>(
    request: &CompilerRequest,
    targets: impl IntoIterator<Item = &'a ProgramTarget>,
) -> Result<u64, CompilerError> {
    let mut bytes = 0;
    for target in targets {
        request.work(1)?;
        let length = match target {
            ProgramTarget::File(path) | ProgramTarget::Project(path) => {
                path.as_os_str().as_encoded_bytes().len()
            }
            ProgramTarget::Virtual(file) => file.len(),
        };
        bytes = checked_resident_add(
            request,
            bytes,
            u64::try_from(length).map_err(|_| request.fail(CompilerError::AllocationFailed))?,
        )?;
    }
    Ok(bytes)
}

struct OpenProgram {
    target: ProgramTarget,
    session: Session,
}

fn add_retirement_work(
    request: &CompilerRequest,
    left: u64,
    right: u64,
) -> Result<u64, CompilerError> {
    left.checked_add(right)
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))
}

fn scalar_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(1)?;
    Ok(1)
}

fn charge_program_membership_retirement_walk(
    request: &CompilerRequest,
    retained: &[bool],
) -> Result<(), CompilerError> {
    request.work(1)?;
    for _ in retained {
        request.work(1)?;
    }
    Ok(())
}

fn collect_program_membership_with_request(
    request: &CompilerRequest,
    count: usize,
    mut keep: impl FnMut(usize) -> Result<bool, CompilerError>,
) -> Result<Vec<bool>, CompilerError> {
    admit_scalar_collection_owner(request)?;
    let mut retained = Vec::new();
    let mut capacity = 0;
    let collected = (|| -> Result<(), CompilerError> {
        for index in 0..count {
            request.work(1)?;
            let keep = keep(index)?;
            admit_scalar_owner(request)?;
            request.push_vec(&mut retained, &mut capacity, keep)?;
        }
        Ok(())
    })();
    if let Err(error) = collected {
        if request.poll().is_ok() {
            charge_program_membership_retirement_walk(request, &retained)?;
        }
        drop(retained);
        return Err(error);
    }
    Ok(retained)
}

fn append_transferred_values<T>(
    request: &CompilerRequest,
    target: &mut Vec<T>,
    capacity: &mut u64,
    values: Vec<T>,
) -> Result<(), CompilerError> {
    if target.is_empty() && !values.is_empty() {
        admit_scalar_collection_owner(request)?;
    }
    let required = target
        .len()
        .checked_add(values.len())
        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
    request.reserve_vec(target, capacity, required)?;
    let transfer =
        u64::try_from(values.len()).map_err(|_| request.fail(CompilerError::AllocationFailed))?;
    let source_shell = u64::from(!values.is_empty());
    request.work(
        transfer
            .checked_add(source_shell)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?,
    )?;
    target.extend(values);
    request.poll()
}

fn option_scalar_retirement_work(
    request: &CompilerRequest,
    present: bool,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    if present {
        add_retirement_work(request, 1, scalar_retirement_work(request)?)
    } else {
        Ok(1)
    }
}

fn service_base_retirement_work(
    request: &CompilerRequest,
    current: bool,
    confined: bool,
) -> Result<u64, CompilerError> {
    let mut work = 3;
    work = add_retirement_work(request, work, 1 + u64::from(current))?;
    add_retirement_work(request, work, 1 + u64::from(confined))
}

fn program_target_retirement_work(request: &CompilerRequest) -> Result<u64, CompilerError> {
    request.work(2)?;
    Ok(2)
}

fn open_program_retirement_work(
    request: &CompilerRequest,
    program: &OpenProgram,
) -> Result<u64, CompilerError> {
    open_program_parts_retirement_work(request, &program.target, &program.session)
}

fn open_program_parts_retirement_work(
    request: &CompilerRequest,
    _target: &ProgramTarget,
    session: &Session,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    let work = add_retirement_work(request, 1, program_target_retirement_work(request)?)?;
    add_retirement_work(
        request,
        work,
        session.retirement_work_with_request(request)?,
    )
}

fn open_program_after_target_retirement_work(
    request: &CompilerRequest,
    session: &Session,
) -> Result<u64, CompilerError> {
    request.work(1)?;
    add_retirement_work(request, 1, session.retirement_work_with_request(request)?)
}

#[derive(Clone, Copy)]
enum WorkspacePrograms<'a> {
    Published(&'a [OpenProgram]),
    Prepared(&'a [ProgramView<'a>]),
}

#[derive(Clone, Copy)]
pub(crate) struct WorkspaceView<'a> {
    programs: WorkspacePrograms<'a>,
    current: Option<usize>,
}

impl<'a> WorkspaceView<'a> {
    fn len(self) -> usize {
        match self.programs {
            WorkspacePrograms::Published(programs) => programs.len(),
            WorkspacePrograms::Prepared(programs) => programs.len(),
        }
    }

    fn get(self, index: usize) -> Option<ProgramView<'a>> {
        match self.programs {
            WorkspacePrograms::Published(programs) => {
                programs.get(index).map(|program| program.session.view())
            }
            WorkspacePrograms::Prepared(programs) => programs.get(index).copied(),
        }
    }

    pub(crate) fn sessions(self) -> impl ExactSizeIterator<Item = ProgramView<'a>> {
        (0..self.len()).map(move |index| self.get(index).expect("workspace membership"))
    }

    #[cfg(test)]
    fn find(self, file: &str) -> Option<usize> {
        self.current
            .filter(|index| {
                self.get(*index)
                    .is_some_and(|program| program.index_of(file).unwrap().is_some())
            })
            .or_else(|| {
                (0..self.len()).rposition(|index| {
                    self.get(index)
                        .is_some_and(|program| program.index_of(file).unwrap().is_some())
                })
            })
    }

    fn find_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        if let Some(index) = self.current
            && let Some(program) = self.get(index)
            && program.index_of_with_request(request, file)?.is_some()
        {
            return Ok(Some(index));
        }
        for index in (0..self.len()).rev() {
            request.work(1)?;
            if let Some(program) = self.get(index)
                && program.index_of_with_request(request, file)?.is_some()
            {
                return Ok(Some(index));
            }
        }
        request.poll()?;
        Ok(None)
    }

    #[cfg(test)]
    pub(crate) fn session_of(self, file: &str) -> Option<ProgramView<'a>> {
        self.get(self.find(file)?)
    }

    pub(crate) fn session_of_with_request(
        self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<ProgramView<'a>>, CompilerError> {
        match self.find_with_request(request, file)? {
            Some(index) => Ok(self.get(index)),
            None => Ok(None),
        }
    }

    pub(crate) fn positions_with_request<'r>(
        self,
        request: &'r CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'r>>, QueryError> {
        request.work(1)?;
        if let Some(program) = self.current.and_then(|index| self.get(index))
            && let Some(positions) = program.positions_with_request(request, file)?
        {
            return Ok(Some(positions));
        }
        for index in (0..self.len()).rev() {
            request.work(1)?;
            if let Some(program) = self.get(index)
                && let Some(positions) = program.positions_with_request(request, file)?
            {
                return Ok(Some(positions));
            }
        }
        request.poll()?;
        Ok(None)
    }

    pub(crate) fn diagnostics(
        self,
        request: &CompilerRequest,
    ) -> Result<Vec<FileDiagnostic>, QueryError> {
        Ok(wizc::api::workspace_diagnostics_with_request(
            request,
            self.sessions(),
        )?)
    }
}

#[derive(Clone)]
enum ProgramTarget {
    File(PathBuf),
    Project(PathBuf),
    Virtual(String),
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ProjectLoadFailure {
    Stop,
    Recover,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParamType {
    String,
    Position,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ParamRule {
    Required,
    ExactlyOne(&'static str),
}

pub struct Param {
    pub name: &'static str,
    pub kind: ParamType,
    pub rule: ParamRule,
    pub about: &'static str,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum QueryKind {
    Open,
    Edit,
    Diagnostics,
    TypeAt,
    ExpectedType,
    AllowedEffects,
    Symbols,
    Members,
    Hover,
    Definition,
    Rename,
    Holes,
    Fits,
    ContextFor,
    PrefixTypability,
    Effects,
    Capabilities,
    AuthorityTransition,
    Format,
    Explain,
    Explained,
    Sarif,
}

const fn text(name: &'static str, rule: ParamRule, about: &'static str) -> Param {
    Param {
        name,
        kind: ParamType::String,
        rule,
        about,
    }
}

const fn position(name: &'static str, about: &'static str) -> Param {
    Param {
        name,
        kind: ParamType::Position,
        rule: ParamRule::Required,
        about,
    }
}

/// One query the service answers, with the shape of its parameters.
pub struct Query {
    kind: QueryKind,
    pub name: &'static str,
    pub summary: &'static str,
    pub params: &'static [Param],
}

pub const QUERIES: &[Query] = &[
    Query {
        kind: QueryKind::Open,
        name: "open",
        summary: "Open an entry file and everything it imports, or a project directory.",
        params: &[
            text(
                "file",
                ParamRule::ExactlyOne("target"),
                "path to an entry .wzi file",
            ),
            text(
                "root",
                ParamRule::ExactlyOne("target"),
                "path to a project directory instead",
            ),
        ],
    },
    Query {
        kind: QueryKind::Edit,
        name: "edit",
        summary: "Replace one file's text and re-check the program.",
        params: &[
            text("file", ParamRule::Required, "path of the open file"),
            text("source", ParamRule::Required, "its new full text"),
        ],
    },
    Query {
        kind: QueryKind::Diagnostics,
        name: "diagnostics",
        summary: "Every diagnostic in the program, with machine-applicable fixes.",
        params: &[],
    },
    Query {
        kind: QueryKind::TypeAt,
        name: "typeAt",
        summary: "The type of the expression at a position.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::ExpectedType,
        name: "expectedType",
        summary: "The type a value written at this position has to have, including \
                  between tokens, where nothing is written yet.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::AllowedEffects,
        name: "allowedEffects",
        summary: "What a function may do here: the enclosing `uses` clause.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Symbols,
        name: "symbols",
        summary: "Everything nameable at a position, with types.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Members,
        name: "members",
        summary: "What can follow a member or path access here: public module items, \
                  legal fields or variants, and receiver-callable functions.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Hover,
        name: "hover",
        summary: "What the compiler knows about the thing at a position.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Definition,
        name: "definition",
        summary: "Where the name at a position was written.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::Rename,
        name: "rename",
        summary: "A revision-stamped semantic workspace rename, including file renames.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
            text(
                "new_name",
                ParamRule::Required,
                "the canonical replacement name",
            ),
        ],
    },
    Query {
        kind: QueryKind::Holes,
        name: "holes",
        summary: "Every `???` in the program: the type that belongs there, what a \
                  function here may do, what is in scope, and ranked ways to fill it.",
        params: &[],
    },
    Query {
        kind: QueryKind::Fits,
        name: "fits",
        summary: "The same, for the position under a cursor, whether or not a `???` \
                  is written there. A cursor is a hole.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::ContextFor,
        name: "contextFor",
        summary: "Everything that bears on the gap at a position: the type that belongs                   there, what is in scope, what would fit, and the declarations a reader                   needs: the expected type's own, and every candidate's.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
        ],
    },
    Query {
        kind: QueryKind::PrefixTypability,
        name: "prefixTypability",
        summary: "Whether the file's text before a position can still extend to a well-typed \
                  program: possible with a completion witness, impossible with a sound \
                  argument, or unknown with its reason.",
        params: &[
            text("file", ParamRule::Required, "path"),
            position("line", "zero-based line"),
            position("column", "zero-based column"),
            position(
                "expectedRevision",
                "the published source revision the answer must hold for",
            ),
        ],
    },
    Query {
        kind: QueryKind::Effects,
        name: "effects",
        summary: "What every function in the program can do.",
        params: &[],
    },
    Query {
        kind: QueryKind::Capabilities,
        name: "capabilities",
        summary: "The derived authority manifest of the program containing a file: inferred \
                  requirements and each declaration's inferred authority beside its declared \
                  ceiling.",
        params: &[text(
            "file",
            ParamRule::Required,
            "path of a file in the program",
        )],
    },
    Query {
        kind: QueryKind::AuthorityTransition,
        name: "authorityTransition",
        summary: "Compare a source declaration with a noncommitting candidate; authority, capture facts and uncertainty remain distinct.",
        params: &[
            text(
                "file",
                ParamRule::Required,
                "path of exactly one retained ordinary source",
            ),
            text(
                "source",
                ParamRule::Required,
                "complete replacement source; never published",
            ),
            position("expectedRevision", "actual published source revision"),
            position("beforeLine", "zero-based declaration-name line"),
            position("beforeColumn", "zero-based UTF-16 declaration-name column"),
            position("afterLine", "zero-based candidate declaration-name line"),
            position(
                "afterColumn",
                "zero-based UTF-16 candidate declaration-name column",
            ),
        ],
    },
    Query {
        kind: QueryKind::Format,
        name: "format",
        summary: "One file in canonical style.",
        params: &[text("file", ParamRule::Required, "path")],
    },
    Query {
        kind: QueryKind::Explain,
        name: "explain",
        summary: "The long-form explanation of a diagnostic code.",
        params: &[text(
            "code",
            ParamRule::Required,
            "a diagnostic code, such as missing-effect",
        )],
    },
    Query {
        kind: QueryKind::Explained,
        name: "explained",
        summary: "Every diagnostic code that has a long-form explanation.",
        params: &[],
    },
    Query {
        kind: QueryKind::Sarif,
        name: "sarif",
        summary: "The diagnostics as SARIF 2.1.0, for code scanning and CI interop.",
        params: &[],
    },
];

impl Service {
    pub fn new() -> Service {
        Service {
            programs: Vec::new(),
            buffers: Vec::new(),
            current: None,
            root: None,
            limits: ServiceLimits::V1,
        }
    }

    #[cfg(test)]
    fn with_limits(limits: ServiceLimits) -> Service {
        Service {
            limits,
            ..Service::new()
        }
    }

    pub(crate) fn within(root: Arc<wizc::project::ConfinedSourceRoot>) -> Service {
        Service {
            root: Some(root),
            ..Service::new()
        }
    }

    pub(crate) fn within_with_request(
        request: &CompilerRequest,
        root: &Arc<wizc::project::ConfinedSourceRoot>,
    ) -> Result<Service, CompilerError> {
        let retirement = service_base_retirement_work(request, false, true)?;
        request.work(retirement)?;
        Ok(Service::within(Arc::clone(root)))
    }

    pub(crate) fn retirement_work_with_request(
        &self,
        request: &CompilerRequest,
    ) -> Result<u64, CompilerError> {
        request.poll()?;
        let mut work =
            service_base_retirement_work(request, self.current.is_some(), self.root.is_some())?;
        request.work(1)?;
        request.work(1)?;
        for program in &self.programs {
            work = add_retirement_work(
                request,
                work,
                open_program_retirement_work(request, program)?,
            )?;
        }

        request.work(1)?;
        for _ in &self.buffers {
            request.work(3)?;
            work = add_retirement_work(request, work, 3)?;
        }

        option_scalar_retirement_work(request, self.current.is_some())?;
        option_scalar_retirement_work(request, self.root.is_some())?;
        request.poll()?;
        Ok(work)
    }

    fn load_target(
        &self,
        request: &CompilerRequest,
        target: &ProgramTarget,
        failure: ProjectLoadFailure,
    ) -> Result<Session, CompilerError> {
        target.load_confined_with_failure(request, &self.buffers, self.root.as_deref(), failure)
    }

    /// The session that knows a file, if any.
    #[cfg(test)]
    pub fn session_of(&self, file: &str) -> Option<&Session> {
        self.find(file).map(|index| &self.programs[index].session)
    }

    pub(crate) fn view(&self) -> WorkspaceView<'_> {
        WorkspaceView {
            programs: WorkspacePrograms::Published(&self.programs),
            current: self.current,
        }
    }

    /// Every open program, so a whole-workspace answer misses nothing.
    pub fn sessions(&self) -> impl Iterator<Item = &Session> {
        self.programs.iter().map(|program| &program.session)
    }

    /// Opens a program from source the client is holding, which may never have
    /// been written to disk.
    #[cfg(test)]
    pub fn open_buffer(&mut self, file: &str, source: String) -> Result<(), QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let opened = self.open_buffer_with_request(&request, file, source);
        publish_prepared_query(&request, opened)
    }

    #[cfg(test)]
    pub(crate) fn open_buffer_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
    ) -> Result<(), QueryError> {
        self.open_buffer_prepared_with_request(request, file, source, || Ok(()))
    }

    #[cfg(test)]
    pub(crate) fn open_buffer_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.open_buffer_view_prepared_with_request(request, file, source, |_| prepare())
    }

    pub(crate) fn open_buffer_view_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        source: String,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_view_prepared_with_request(
            request,
            BufferChange::Open {
                file,
                source: &source,
            },
            prepare,
        )
    }

    /// Forgets a document the client closed.
    ///
    /// Only the program it *anchors* goes with it: closing a module someone
    /// peeked at must not take the file that imports it, which is still open
    /// in front of the user.
    #[cfg(test)]
    pub fn close(&mut self, file: &str) -> Result<(), QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let closed = self.close_with_request(&request, file);
        publish_prepared_query(&request, closed)
    }

    #[cfg(test)]
    pub(crate) fn close_with_request(
        &mut self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<(), QueryError> {
        self.close_prepared_with_request(request, file, || Ok(()))
    }

    #[cfg(test)]
    pub(crate) fn close_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        prepare: impl FnOnce() -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.close_view_prepared_with_request(request, file, |_| prepare())
    }

    pub(crate) fn close_view_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        file: &str,
        prepare: impl FnOnce(WorkspaceView<'_>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        self.change_buffer_view_prepared_with_request(
            request,
            BufferChange::Close { file },
            prepare,
        )
    }

    #[cfg(test)]
    fn find(&self, file: &str) -> Option<usize> {
        self.view().find(file)
    }

    fn find_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<Option<usize>, CompilerError> {
        self.view().find_with_request(request, file)
    }

    /// Runs one query. `Err` is a message for the client, never a panic: a
    /// service that dies on a malformed request is a service an editor cannot
    /// keep open.
    #[cfg(test)]
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, QueryError> {
        self.call_with_transport(method, params, &[])
    }

    /// Permits names owned by a frontend wrapper without copying its payload.
    #[cfg(test)]
    pub(crate) fn call_with_transport(
        &mut self,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        let request = CompilerRequest::new(CompilerProfile::default());
        let answer = if transport_params.is_empty() {
            self.call_with_request(&request, method, params)
        } else {
            self.call_prepared_with_request(&request, method, params, transport_params, |answer| {
                Ok(answer.to_value())
            })
        };
        publish_prepared_query(&request, answer)
    }

    #[cfg(test)]
    pub(crate) fn call_with_request(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
    ) -> Result<Value, QueryError> {
        self.call_prepared_with_request(
            request,
            method,
            params,
            &[],
            |answer| Ok(answer.to_value()),
        )
    }

    pub(crate) fn open_project_recoverable_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        root: &str,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let target_retirement = program_target_retirement_work(request)?;
        request.work(target_retirement)?;
        let target = ProgramTarget::Project(PathBuf::from(request.copy_text(root)?));
        self.open_target_prepared_with_request(
            request,
            target,
            ProjectLoadFailure::Recover,
            prepare,
        )
    }

    fn open_target_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        target: ProgramTarget,
        failure: ProjectLoadFailure,
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        if let Some(root) = &self.root {
            match &target {
                ProgramTarget::File(path) | ProgramTarget::Project(path) => {
                    root.admit_with_request(request, path)?;
                }
                ProgramTarget::Virtual(_) => {}
            }
        }
        let mut existing = None;
        for (index, program) in self.programs.iter().enumerate() {
            request.work(1)?;
            if program.target.same_as_with_request(request, &target)? {
                existing = Some(index);
                break;
            }
        }
        if let Some(index) = existing {
            let files = self.programs[index]
                .session
                .view()
                .files_with_request(request)?;
            let response = prepare_query_answer(
                request,
                QueryAnswer::Files {
                    files,
                    workspace: None,
                },
                prepare,
            )?;
            request.work(1)?;
            request.try_publish()?;
            self.current = Some(index);
            return Ok(response);
        }
        let session = self.load_target(request, &target, failure)?;
        let abandoned_retirement = open_program_after_target_retirement_work(request, &session)?;
        request.work(abandoned_retirement)?;
        let files = session.view().files_with_request(request)?;
        let retained =
            collect_program_membership_with_request(request, self.programs.len(), |index| {
                let program = &self.programs[index];
                let keep = match (&target, &program.target) {
                    (ProgramTarget::Project(_), ProgramTarget::File(entry)) => session
                        .index_of_with_request(request, path_text_with_request(request, entry)?)?
                        .is_none(),
                    _ => true,
                };
                Ok(keep)
            })?;
        let required = self
            .programs
            .len()
            .checked_add(1)
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        charge_program_membership_retirement_walk(request, &retained)?;
        let mut committed_retirement = 0;
        for (program, keep) in self.programs.iter().zip(&retained) {
            request.work(1)?;
            if !keep {
                committed_retirement = add_retirement_work(
                    request,
                    committed_retirement,
                    open_program_retirement_work(request, program)?,
                )?;
            }
        }
        let commit_work = u64::try_from(self.programs.len())
            .map_err(|_| request.fail(CompilerError::AllocationFailed))?
            .checked_add(4)
            .and_then(|work| work.checked_add(committed_retirement))
            .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
        request.work(commit_work)?;
        let mut next_programs = Vec::new();
        let mut next_capacity = 0;
        request.reserve_vec(&mut next_programs, &mut next_capacity, required)?;
        let target_text_bytes = resident_target_text_bytes(
            request,
            self.programs
                .iter()
                .zip(&retained)
                .filter_map(|(program, keep)| keep.then_some(&program.target))
                .chain(std::iter::once(&target)),
        )?;
        self.limits.admit(
            request,
            self.programs
                .iter()
                .zip(&retained)
                .filter(|(_, keep)| **keep)
                .map(|(program, _)| program.session.retained_input_usage_with_request(request))
                .chain(std::iter::once(
                    session.retained_input_usage_with_request(request),
                )),
            target_text_bytes,
            &self.buffers,
        )?;
        let response = prepare_query_answer(
            request,
            QueryAnswer::Files {
                files,
                workspace: None,
            },
            prepare,
        )?;
        request.try_publish()?;
        for (program, keep) in std::mem::take(&mut self.programs).into_iter().zip(retained) {
            if keep {
                next_programs.push(program);
            }
        }
        next_programs.push(OpenProgram { target, session });
        self.programs = next_programs;
        self.current = Some(self.programs.len() - 1);
        Ok(response)
    }

    pub(crate) fn call_prepared_with_request<'request, R>(
        &mut self,
        request: &'request CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
        prepare: impl FnOnce(&QueryAnswer<'request>) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let kind = validate_query(request, method, params, transport_params)?;
        match kind {
            QueryKind::Open => {
                // Opening a file that is already covered is a no-op, not a
                // second copy that `edit` will never reach.
                if let Some(file) = params.get("file").and_then(Value::as_str)
                    && let Some(index) = self.find_with_request(request, file)?
                {
                    let files = self.programs[index]
                        .session
                        .view()
                        .files_with_request(request)?;
                    let response = prepare_query_answer(
                        request,
                        QueryAnswer::Files {
                            files,
                            workspace: None,
                        },
                        prepare,
                    )?;
                    request.work(1)?;
                    request.try_publish()?;
                    self.current = Some(index);
                    return Ok(response);
                }
                let target_retirement = program_target_retirement_work(request)?;
                request.work(target_retirement)?;
                let target = if let Some(file) = params.get("file") {
                    ProgramTarget::File(PathBuf::from(
                        request.copy_text(value_text(request, file, "file")?)?,
                    ))
                } else if let Some(root) = params.get("root") {
                    ProgramTarget::Project(PathBuf::from(
                        request.copy_text(value_text(request, root, "root")?)?,
                    ))
                } else {
                    return Err(request_error(
                        request,
                        format_args!("open needs exactly one of `file` or `root`"),
                    ));
                };
                self.open_target_prepared_with_request(
                    request,
                    target,
                    ProjectLoadFailure::Stop,
                    prepare,
                )
            }
            QueryKind::Edit => {
                let file = value_text(
                    request,
                    params
                        .get("file")
                        .ok_or_else(|| request_error(request, format_args!("edit needs `file`")))?,
                    "file",
                )?;
                let source = value_text(
                    request,
                    params.get("source").ok_or_else(|| {
                        request_error(request, format_args!("edit needs `source`"))
                    })?,
                    "source",
                )?;
                self.change_buffer_prepared_with_request(
                    request,
                    BufferChange::Edit { file, source },
                    || prepare_query_answer(request, QueryAnswer::Edited, prepare),
                )
            }
            QueryKind::AuthorityTransition => {
                let file = value_text(request, &params["file"], "file")?;
                let source = value_text(request, &params["source"], "source")?;
                let revision = params["expectedRevision"].as_u64().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("expectedRevision must be an unsigned integer"),
                    )
                })?;
                if let Some(root) = &self.root {
                    root.admit_with_request(request, Path::new(file))?;
                }
                let mut selected = None;
                for (index, program) in self.programs.iter().enumerate() {
                    request.work(1)?;
                    if program
                        .session
                        .index_of_with_request(request, file)?
                        .is_some()
                    {
                        if selected.is_some() {
                            return Err(request_error(
                                request,
                                format_args!("`{file}` belongs to more than one published program"),
                            ));
                        }
                        selected = Some(index);
                    }
                }
                let index = selected
                    .ok_or_else(|| request_error(request, format_args!("`{file}` is not open")))?;
                let before = At {
                    line: number(request, &params["beforeLine"], "beforeLine")?,
                    column: number(request, &params["beforeColumn"], "beforeColumn")?,
                };
                let after = At {
                    line: number(request, &params["afterLine"], "afterLine")?,
                    column: number(request, &params["afterColumn"], "afterColumn")?,
                };
                let answer = self.programs[index]
                    .session
                    .authority_transition_utf16_with_request(
                        request, file, source, revision, before, after,
                    )?;
                let response = prepare_query_answer(
                    request,
                    QueryAnswer::AuthorityTransition(answer),
                    prepare,
                )?;
                request.try_publish()?;
                Ok(response)
            }
            kind => {
                let value = self.read_query(request, kind, params)?;
                let response = prepare_query_answer(request, value, prepare)?;
                request.try_publish()?;
                Ok(response)
            }
        }
    }

    #[cfg(test)]
    pub(crate) fn read_with_request(
        &self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        request.poll()?;
        let kind = validate_query(request, method, params, transport_params)?;
        let answer = self.read_query(request, kind, params)?;
        prepare_query_answer(request, answer, |answer| Ok(answer.to_value()))
    }

    fn read_query<'request>(
        &self,
        request: &'request CompilerRequest,
        kind: QueryKind,
        params: &Value,
    ) -> Result<QueryAnswer<'request>, QueryError> {
        match kind {
            QueryKind::Open | QueryKind::Edit | QueryKind::AuthorityTransition => {
                Err(request_error(
                    request,
                    format_args!("a read-only query cannot open or edit a program"),
                ))
            }
            QueryKind::Diagnostics => {
                self.any_open_with_request(request)?;
                Ok(QueryAnswer::Diagnostics(self.view().diagnostics(request)?))
            }
            QueryKind::TypeAt => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::TypeAt(
                    session.type_at_with_request(request, file, offset)?,
                ))
            }
            QueryKind::ExpectedType => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::ExpectedType(
                    session.expected_type_with_request(request, file, offset)?,
                ))
            }
            QueryKind::AllowedEffects => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::AllowedEffects(
                    session.allowed_effects_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Symbols => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Symbols(
                    session.symbols_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Members => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Symbols(
                    session.members_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Hover => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Hover(
                    session.hover_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Definition => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Definition(
                    session.definition_with_request(request, file, offset)?,
                ))
            }
            QueryKind::Rename => {
                let (file, offset) = self.position_with_request(request, params)?;
                let new_name = value_text(
                    request,
                    params.get("new_name").ok_or_else(|| {
                        request_error(request, format_args!("rename needs `new_name`"))
                    })?,
                    "new_name",
                )?;
                let session = self.for_file_with_request(request, file)?;
                session
                    .rename_with_request(request, file, offset, new_name)
                    .map(QueryAnswer::Rename)
                    .map_err(|failure| rename_query_error(request, failure))
            }
            QueryKind::Holes => {
                self.any_open_with_request(request)?;
                let mut all = Vec::new();
                let mut capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let holes = session.holes_with_request(request)?;
                    append_transferred_values(request, &mut all, &mut capacity, holes)?;
                }
                Ok(QueryAnswer::Holes(all))
            }
            QueryKind::Fits => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Fits(
                    session.fits_with_request(request, file, offset)?,
                ))
            }
            QueryKind::ContextFor => {
                let (file, offset) = self.position_with_request(request, params)?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::ContextFor(
                    session.context_for_with_request(request, file, offset)?,
                ))
            }
            QueryKind::PrefixTypability => {
                let (file, offset) = self.position_with_request(request, params)?;
                let revision = params["expectedRevision"].as_u64().ok_or_else(|| {
                    request_error(
                        request,
                        format_args!("expectedRevision must be an unsigned integer"),
                    )
                })?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::PrefixTypability(
                    session.prefix_typability_with_request(request, file, offset, revision)?,
                ))
            }
            QueryKind::Effects => {
                self.any_open_with_request(request)?;
                let mut all = Vec::new();
                let mut capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let effects = session.effects_with_request(request)?;
                    append_transferred_values(request, &mut all, &mut capacity, effects)?;
                }
                Ok(QueryAnswer::Effects(all))
            }
            QueryKind::Capabilities => {
                let file = value_text(
                    request,
                    params.get("file").ok_or_else(|| {
                        request_error(request, format_args!("capabilities needs `file`"))
                    })?,
                    "file",
                )?;
                let session = self.for_file_with_request(request, file)?;
                Ok(QueryAnswer::Capabilities(
                    wizc::authority::manifest_with_request(session, request)?,
                ))
            }
            QueryKind::Format => {
                let file = value_text(
                    request,
                    params.get("file").ok_or_else(|| {
                        request_error(request, format_args!("format needs `file`"))
                    })?,
                    "file",
                )?;
                let session = self.for_file_with_request(request, file)?;
                match session.format_with_request(request, file) {
                    Ok(Some(text)) => Ok(QueryAnswer::Formatted(text)),
                    Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                        Ok(QueryAnswer::FormatDiagnostics(diagnostics))
                    }
                    Err(wizc::fmt::FormatError::Compiler(error)) => Err(error.into()),
                    Ok(None) => Err(request_error(request, format_args!("`{file}` is not open"))),
                }
            }
            QueryKind::Explain => {
                let code = value_text(
                    request,
                    params.get("code").ok_or_else(|| {
                        request_error(request, format_args!("explain needs `code`"))
                    })?,
                    "code",
                )?;
                admit_scalar_owner(request)?;
                Ok(QueryAnswer::Explain {
                    code: request.copy_text(code)?,
                    explanation: wizc::explain::explain_with_request(request, code)?,
                })
            }
            QueryKind::Explained => Ok(QueryAnswer::Explained(
                wizc::explain::explained_with_request(request)?,
            )),
            QueryKind::Sarif => {
                self.any_open_with_request(request)?;
                let mut found = Vec::new();
                let mut found_capacity = 0;
                let mut sources = Vec::new();
                let mut source_capacity = 0;
                for session in self.sessions() {
                    request.work(1)?;
                    let diagnostics = session.diagnostics_with_request(request)?;
                    append_transferred_values(
                        request,
                        &mut found,
                        &mut found_capacity,
                        diagnostics,
                    )?;
                    let required = sources
                        .len()
                        .checked_add(session.modules.len())
                        .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
                    if sources.is_empty() && required != 0 {
                        admit_scalar_collection_owner(request)?;
                    }
                    request.reserve_vec(&mut sources, &mut source_capacity, required)?;
                    for module in &session.modules {
                        admit_scalar_owner(request)?;
                        request.push_vec(
                            &mut sources,
                            &mut source_capacity,
                            (module.path.as_str(), module.source.as_str()),
                        )?;
                    }
                }
                let report = wizc::api::owned_sarif_report_with_request(request, found, &sources)?;
                let retirement = u64::try_from(sources.len())
                    .ok()
                    .and_then(|work| work.checked_add(u64::from(!sources.is_empty())))
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
                request.work(retirement)?;
                drop(sources);
                Ok(QueryAnswer::Sarif(report))
            }
        }
    }

    fn any_open_with_request(&self, request: &CompilerRequest) -> Result<(), QueryError> {
        request.work(1)?;
        if self.programs.is_empty() {
            return Err(request_error(
                request,
                format_args!("no program is open: call `open` first"),
            ));
        }
        Ok(())
    }

    pub(crate) fn for_file_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
    ) -> Result<&Session, QueryError> {
        self.any_open_with_request(request)?;
        match self.find_with_request(request, file)? {
            Some(index) => Ok(&self.programs[index].session),
            None => Err(request_error(request, format_args!("`{file}` is not open"))),
        }
    }

    /// A file and an offset from an editor's line and column.
    fn position_with_request<'params>(
        &self,
        request: &CompilerRequest,
        params: &'params Value,
    ) -> Result<(&'params str, u32), QueryError> {
        let file = value_text(
            request,
            params
                .get("file")
                .ok_or_else(|| request_error(request, format_args!("this query needs `file`")))?,
            "file",
        )?;
        let line = number(
            request,
            params
                .get("line")
                .ok_or_else(|| request_error(request, format_args!("this query needs `line`")))?,
            "line",
        )?;
        let column = number(
            request,
            params
                .get("column")
                .ok_or_else(|| request_error(request, format_args!("this query needs `column`")))?,
            "column",
        )?;
        let session = self.for_file_with_request(request, file)?;
        let positions = session
            .view()
            .positions_with_request(request, file)?
            .ok_or_else(|| request_error(request, format_args!("`{file}` is not open")))?;
        let offset = positions.scalar_offset(line, column)?;
        positions.retire_with_request(request)?;
        let offset = offset.ok_or_else(|| {
            request_error(
                request,
                format_args!("{file}:{line}:{column} is not in the file"),
            )
        })?;
        Ok((file, offset))
    }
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

impl ProgramTarget {
    fn load_confined(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
    ) -> Result<Session, CompilerError> {
        self.load_confined_with_failure(request, sources, confined, ProjectLoadFailure::Stop)
    }

    fn load_confined_with_failure(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
        failure: ProjectLoadFailure,
    ) -> Result<Session, CompilerError> {
        match self {
            ProgramTarget::File(file) => match confined {
                Some(root) => {
                    Session::open_confined_with_sources_with_request(request, root, file, sources)
                }
                None => Session::open_with_sources_with_request(request, file, sources),
            },
            ProgramTarget::Project(project) => match confined {
                Some(root) => Session::open_project_confined_with_sources_with_request(
                    request, root, project, sources,
                ),
                None if failure == ProjectLoadFailure::Recover => {
                    Session::open_project_recoverable_with_sources_with_request(
                        request, project, sources,
                    )
                }
                None => Session::open_project_with_sources_with_request(request, project, sources),
            },
            ProgramTarget::Virtual(file) => {
                let mut found = None;
                for (open, source) in sources {
                    request.work(1)?;
                    if wizc::project::same_file_with_request(request, open, file)? {
                        found = Some(source.as_str());
                        break;
                    }
                }
                let Some(source) = found else {
                    return Err(CompilerError::Load(
                        wizc::project::LoadError::missing_buffer_with_request(request, file)?,
                    ));
                };
                Session::from_buffer_with_request(request, file, source)
            }
        }
    }

    fn same_as_with_request(
        &self,
        request: &CompilerRequest,
        other: &ProgramTarget,
    ) -> Result<bool, CompilerError> {
        match (self, other) {
            (ProgramTarget::File(left), ProgramTarget::File(right))
            | (ProgramTarget::Project(left), ProgramTarget::Project(right)) => {
                Ok(wizc::project::same_file_with_request(
                    request,
                    path_text_with_request(request, left)?,
                    path_text_with_request(request, right)?,
                )?)
            }
            (ProgramTarget::Virtual(left), ProgramTarget::Virtual(right)) => {
                Ok(wizc::project::same_file_with_request(request, left, right)?)
            }
            _ => Ok(false),
        }
    }

    #[cfg(test)]
    fn is_document(&self, file: &str) -> bool {
        match self {
            ProgramTarget::File(entry) => wizc::project::same_file(&entry.to_string_lossy(), file),
            ProgramTarget::Virtual(open) => wizc::project::same_file(open, file),
            ProgramTarget::Project(_) => false,
        }
    }

    #[cfg(test)]
    fn same_as(&self, other: &ProgramTarget) -> bool {
        match (self, other) {
            (ProgramTarget::File(left), ProgramTarget::File(right))
            | (ProgramTarget::Project(left), ProgramTarget::Project(right)) => {
                wizc::project::same_file(&left.to_string_lossy(), &right.to_string_lossy())
            }
            (ProgramTarget::Virtual(left), ProgramTarget::Virtual(right)) => {
                wizc::project::same_file(left, right)
            }
            _ => false,
        }
    }
}

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}

fn validate_query(
    request: &CompilerRequest,
    method: &str,
    params: &Value,
    transport_params: &[&str],
) -> Result<QueryKind, QueryError> {
    let mut found = None;
    for query in QUERIES {
        request.work(1)?;
        request.lookup(wire_len(request, method.len())?)?;
        if query.name == method {
            found = Some(query);
            break;
        }
    }
    let Some(query) = found else {
        return if method.is_empty() {
            Err(request_error(
                request,
                format_args!("a request needs a `method`"),
            ))
        } else {
            Err(request_error(request, format_args!("no query `{method}`")))
        };
    };
    let object = params.as_object().ok_or_else(|| {
        request_error(
            request,
            format_args!("`{method}` parameters must be an object"),
        )
    })?;
    for name in object.keys() {
        request.work(1)?;
        request.lookup(wire_len(request, name.len())?)?;
        let mut known = false;
        for param in query.params {
            request.work(1)?;
            if param.name == name {
                known = true;
                break;
            }
        }
        if !known {
            for transport in transport_params {
                request.work(1)?;
                if *transport == name {
                    known = true;
                    break;
                }
            }
        }
        if !known {
            return Err(request_error(
                request,
                format_args!("`{method}` has no `{name}` parameter"),
            ));
        }
    }
    for param in query.params {
        request.work(1)?;
        if param.rule == ParamRule::Required {
            request.lookup(wire_len(request, param.name.len())?)?;
            if !object.contains_key(param.name) {
                return Err(request_error(
                    request,
                    format_args!("`{method}` needs `{}`", param.name),
                ));
            }
        }
    }
    for param in query.params {
        request.work(1)?;
        request.lookup(wire_len(request, param.name.len())?)?;
        let Some(value) = object.get(param.name) else {
            continue;
        };
        let valid = match param.kind {
            ParamType::String => value.is_string(),
            ParamType::Position => value.as_u64().is_some(),
        };
        if !valid {
            let expected = match param.kind {
                ParamType::String => "a string",
                ParamType::Position => "a non-negative integer",
            };
            return Err(request_error(
                request,
                format_args!("`{method}` parameter `{}` must be {expected}", param.name),
            ));
        }
    }
    for (index, param) in query.params.iter().enumerate() {
        request.work(1)?;
        let ParamRule::ExactlyOne(group) = param.rule else {
            continue;
        };
        let mut seen_group = false;
        for earlier in &query.params[..index] {
            request.work(1)?;
            if earlier.rule == ParamRule::ExactlyOne(group) {
                seen_group = true;
                break;
            }
        }
        if seen_group {
            continue;
        }
        let mut supplied = 0usize;
        for member in query.params {
            request.work(1)?;
            if member.rule == ParamRule::ExactlyOne(group) {
                request.lookup(wire_len(request, member.name.len())?)?;
                supplied = supplied
                    .checked_add(usize::from(object.contains_key(member.name)))
                    .ok_or_else(|| request.fail(CompilerError::AllocationFailed))?;
            }
        }
        if supplied != 1 {
            return Err(request_error(
                request,
                format_args!(
                    "{method} needs exactly one of {}",
                    ExclusiveNames { query, group }
                ),
            ));
        }
    }
    Ok(query.kind)
}

fn wire_len(request: &CompilerRequest, value: usize) -> Result<u64, QueryError> {
    u64::try_from(value)
        .map_err(|_| QueryError::Compiler(request.fail(CompilerError::AllocationFailed)))
}

fn path_text_with_request<'a>(
    request: &CompilerRequest,
    path: &'a Path,
) -> Result<&'a str, CompilerError> {
    wizc::project::module_path_text_with_request(request, path)
}

struct ExclusiveNames<'a> {
    query: &'a Query,
    group: &'static str,
}

impl fmt::Display for ExclusiveNames<'_> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        let mut separator = "";
        for member in self
            .query
            .params
            .iter()
            .filter(|member| member.rule == ParamRule::ExactlyOne(self.group))
        {
            write!(formatter, "{separator}`{}`", member.name)?;
            separator = " or ";
        }
        Ok(())
    }
}

fn value_text<'a>(
    request: &CompilerRequest,
    value: &'a Value,
    name: &str,
) -> Result<&'a str, QueryError> {
    request.work(1)?;
    request.lookup(wire_len(request, name.len())?)?;
    value
        .as_str()
        .ok_or_else(|| request_error(request, format_args!("`{name}` must be a string")))
}

fn number(request: &CompilerRequest, value: &Value, name: &str) -> Result<u32, QueryError> {
    // Truncating to `u32` would answer for a *different* position, which is
    // worse than refusing.
    request.work(1)?;
    request.lookup(wire_len(request, name.len())?)?;
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| {
            request_error(
                request,
                format_args!("`{name}` must be a number that fits a file"),
            )
        })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    fn scratch(name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let root = std::env::temp_dir().join(format!(
            "wzi-service-{}-{name}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).expect("scratch directory");
        root
    }

    fn write(path: &Path, source: &str) {
        std::fs::write(path, source).expect("source file");
    }

    fn open(service: &mut Service, file: &Path) {
        service
            .call("open", &json!({ "file": file.to_string_lossy() }))
            .expect("program opens");
    }

    #[cfg(unix)]
    fn confined(root: &Path) -> Service {
        Service::within(Arc::new(
            wizc::project::ConfinedSourceRoot::open(root).expect("confined source root"),
        ))
    }

    #[test]
    fn query_owned_text_has_exact_and_partial_cancellation_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = request_error(&measured, format_args!("unknown request"));
        assert_eq!(expected, QueryError::Request("unknown request".to_string()));
        let construction = measured.usage();
        assert!(construction.work > 0);
        assert!(construction.storage > 0);
        expected.retire_with_request(&measured).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 1);
        assert_eq!(complete.storage, construction.storage);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: complete.work,
                storage: complete.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let expected = request_error(&exact, format_args!("unknown request"));
        assert_eq!(expected, QueryError::Request("unknown request".to_string()));
        assert_eq!(exact.usage(), construction);
        expected.retire_with_request(&exact).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: complete.work - 1,
                storage: complete.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let error = request_error(&one_under, format_args!("unknown request"));
        assert_eq!(one_under.usage(), construction);
        let refusal = error.retire_with_request(&one_under).unwrap_err();
        assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(refusal));

        let no_owner = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: 0,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let QueryError::Compiler(error) = request_error(&no_owner, format_args!("unknown request"))
        else {
            panic!("an unadmitted query-owned String was constructed")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(
            no_owner.usage(),
            wizc::compiler_control::CompilerUsage::default()
        );
        assert_eq!(no_owner.try_publish(), Err(error));

        struct CancelAfterText<'a>(&'a CompilerRequest);

        impl fmt::Display for CancelAfterText<'_> {
            fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
                formatter.write_str("partial")?;
                assert!(self.0.cancel_handle().cancel());
                Ok(())
            }
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(
            request_error(&cancelled, format_args!("{}", CancelAfterText(&cancelled))),
            QueryError::Compiler(CompilerError::Cancelled)
        );
        assert!(cancelled.usage().work > "partial".len() as u64);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn query_error_preparation_retires_on_success_and_stops_on_abnormal_exit() {
        let success = CompilerRequest::new(CompilerProfile::default());
        let error = request_error(&success, format_args!("invalid request"));
        let construction = success.usage();
        assert_eq!(
            prepare_query_error(&success, error, |error| Ok(error.to_string())).unwrap(),
            "invalid request"
        );
        assert_eq!(success.usage().work, construction.work + 1);
        success.try_publish().unwrap();

        let refused = CompilerRequest::new(CompilerProfile::default());
        let error = request_error(&refused, format_args!("invalid request"));
        let before = refused.usage();
        let result: Result<(), QueryError> = prepare_query_error(&refused, error, |_| {
            Err(QueryError::Compiler(
                refused.fail(CompilerError::AllocationFailed),
            ))
        });
        assert_eq!(
            result,
            Err(QueryError::Compiler(CompilerError::AllocationFailed))
        );
        assert_eq!(refused.usage(), before);
        assert_eq!(refused.try_publish(), Err(CompilerError::AllocationFailed));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let error = request_error(&cancelled, format_args!("invalid request"));
        let before = cancelled.usage();
        let cancel = cancelled.cancel_handle();
        let result = prepare_query_error(&cancelled, error, |_| {
            assert!(cancel.cancel());
            Ok(())
        });
        assert_eq!(result, Err(QueryError::Compiler(CompilerError::Cancelled)));
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let panicked = CompilerRequest::new(CompilerProfile::default());
        let error = request_error(&panicked, format_args!("invalid request"));
        let before = panicked.usage();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
                panic!("error renderer panic")
            })
        }));
        assert!(panic.is_err());
        assert_eq!(panicked.usage(), before);
        assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn recoverable_load_error_has_exact_and_abnormal_retirement_boundaries() {
        let load_error = |request: &CompilerRequest| {
            QueryError::Compiler(CompilerError::Load(
                wizc::project::LoadError::missing_buffer_with_request(request, "main.wzi").unwrap(),
            ))
        };

        let measured = CompilerRequest::new(CompilerProfile::default());
        let error = load_error(&measured);
        let construction = measured.usage();
        prepare_query_error(&measured, error, |_| Ok(())).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 3);
        assert_eq!(complete.storage, construction.storage);
        measured.try_publish().unwrap();

        let profile = |work| {
            wizc::compiler_control::CompilerLimits {
                work,
                storage: complete.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let exact = CompilerRequest::new(profile(complete.work));
        let error = load_error(&exact);
        assert_eq!(exact.usage(), construction);
        prepare_query_error(&exact, error, |_| Ok(())).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(profile(complete.work - 1));
        let error = load_error(&one_under);
        assert_eq!(one_under.usage(), construction);
        let refusal = prepare_query_error(&one_under, error, |_| Ok(())).unwrap_err();
        let QueryError::Compiler(refusal) = refusal else {
            panic!("load-error retirement must fail through the compiler boundary")
        };
        assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(refusal));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let error = load_error(&cancelled);
        let before = cancelled.usage();
        let cancel = cancelled.cancel_handle();
        assert_eq!(
            prepare_query_error(&cancelled, error, |_| {
                assert!(cancel.cancel());
                Ok(())
            }),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let panicked = CompilerRequest::new(CompilerProfile::default());
        let error = load_error(&panicked);
        let before = panicked.usage();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
                panic!("load-error renderer panic")
            })
        }));
        assert!(panic.is_err());
        assert_eq!(panicked.usage(), before);
        assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
    }

    #[test]
    fn prepared_query_adapter_avoids_republication_and_publishes_recoverable_errors() {
        let published = CompilerRequest::new(CompilerProfile::default());
        published.try_publish().unwrap();
        assert_eq!(publish_prepared_query(&published, Ok(7)), Ok(7));

        let recoverable = CompilerRequest::new(CompilerProfile::default());
        let error = QueryError::Compiler(CompilerError::Load(
            wizc::project::LoadError::missing_buffer_with_request(&recoverable, "main.wzi")
                .unwrap(),
        ));
        assert!(matches!(
            publish_prepared_query::<()>(&recoverable, Err(error)),
            Err(QueryError::Compiler(CompilerError::Load(error)))
                if error.code == "missing-buffer"
        ));
        assert_eq!(recoverable.try_publish(), Err(CompilerError::Invalidated));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            publish_prepared_query::<()>(
                &cancelled,
                Err(QueryError::Compiler(CompilerError::AllocationFailed)),
            ),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn semantic_rename_rejection_has_exact_and_abnormal_retirement_boundaries() {
        let rename_error = || {
            wizc::api::RenameError::Rejected(wizc::api::RenameFailure {
                code: "invalid-rename",
                message: "the requested name is reserved".to_string(),
            })
        };
        let mapped = |request: &CompilerRequest| rename_query_error(request, rename_error());

        let measured = CompilerRequest::new(CompilerProfile::default());
        let error = mapped(&measured);
        assert!(matches!(&error, QueryError::Request(message) if message ==
            "invalid-rename: the requested name is reserved"));
        let construction = measured.usage();
        prepare_query_error(&measured, error, |_| Ok(())).unwrap();
        let complete = measured.usage();
        assert_eq!(complete.work, construction.work + 1);
        assert_eq!(complete.storage, construction.storage);
        measured.try_publish().unwrap();

        let profile = |work| {
            wizc::compiler_control::CompilerLimits {
                work,
                storage: complete.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let exact = CompilerRequest::new(profile(complete.work));
        let error = mapped(&exact);
        assert_eq!(exact.usage(), construction);
        prepare_query_error(&exact, error, |_| Ok(())).unwrap();
        assert_eq!(exact.usage(), complete);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(profile(complete.work - 1));
        let error = mapped(&one_under);
        assert_eq!(one_under.usage(), construction);
        let refusal = prepare_query_error(&one_under, error, |_| Ok(())).unwrap_err();
        let QueryError::Compiler(refusal) = refusal else {
            panic!("rename-error retirement must fail through the compiler boundary")
        };
        assert!(matches!(refusal, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.try_publish(), Err(refusal));

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let error = mapped(&cancelled);
        let before = cancelled.usage();
        let cancel = cancelled.cancel_handle();
        assert_eq!(
            prepare_query_error(&cancelled, error, |_| {
                assert!(cancel.cancel());
                Ok(())
            }),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        let panicked = CompilerRequest::new(CompilerProfile::default());
        let error = mapped(&panicked);
        let before = panicked.usage();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare_query_error(&panicked, error, |_| -> Result<(), QueryError> {
                panic!("rename-error renderer panic")
            })
        }));
        assert!(panic.is_err());
        assert_eq!(panicked.usage(), before);
        assert_eq!(panicked.try_publish(), Err(CompilerError::Invalidated));
    }

    #[cfg(not(target_family = "wasm"))]
    #[test]
    fn confined_service_owner_is_admitted_before_construction() {
        let directory = scratch("confined-service-owner");
        let root = Arc::new(
            wizc::project::ConfinedSourceRoot::open(&directory).expect("confined source root"),
        );

        let measured = CompilerRequest::new(CompilerProfile::default());
        let service = Service::within_with_request(&measured, &root).unwrap();
        let admitted = measured.usage().work;
        assert!(admitted > 0);
        assert_eq!(
            service.retirement_work_with_request(&measured).unwrap(),
            admitted
        );
        assert_eq!(measured.usage().work, 2 * admitted);
        drop(service);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: 2 * admitted,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let service = Service::within_with_request(&exact, &root).unwrap();
        assert_eq!(
            service.retirement_work_with_request(&exact).unwrap(),
            admitted
        );
        drop(service);
        assert_eq!(exact.usage().work, 2 * admitted);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: admitted - 1,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let references = Arc::strong_count(&root);
        let error = match Service::within_with_request(&one_under, &root) {
            Ok(_) => panic!("confined Service was constructed without its owner permit"),
            Err(error) => error,
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(
            one_under.usage(),
            wizc::compiler_control::CompilerUsage::default()
        );
        assert_eq!(Arc::strong_count(&root), references);
        assert_eq!(one_under.try_publish(), Err(error));

        let cancelled = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: admitted,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let service = Service::within_with_request(&cancelled, &root).unwrap();
        assert!(cancelled.cancel_handle().cancel());
        drop(service);
        assert_eq!(cancelled.usage().work, admitted);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));

        drop(root);
        std::fs::remove_dir_all(directory).expect("remove scratch directory");
    }

    fn cancel_second_membership(
        request: &CompilerRequest,
        calls: &std::cell::Cell<usize>,
        boundary: &std::cell::Cell<u64>,
    ) -> Result<Vec<bool>, CompilerError> {
        collect_program_membership_with_request(request, 2, |_| {
            calls.set(calls.get() + 1);
            if calls.get() == 2 {
                boundary.set(request.usage().work);
                assert!(request.cancel_handle().cancel());
                return Err(CompilerError::Cancelled);
            }
            Ok(true)
        })
    }

    #[test]
    fn program_membership_prepays_partial_collection_retirement() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        let calls = std::cell::Cell::new(0);
        let boundary = std::cell::Cell::new(0);
        assert_eq!(
            cancel_second_membership(&measured, &calls, &boundary),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(calls.get(), 2);
        let boundary = boundary.get();
        assert!(boundary > 2);
        assert_eq!(measured.usage().work, boundary);
        assert_eq!(measured.try_publish(), Err(CompilerError::Cancelled));

        let exact = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: boundary,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let calls = std::cell::Cell::new(0);
        let exact_boundary = std::cell::Cell::new(0);
        assert_eq!(
            cancel_second_membership(&exact, &calls, &exact_boundary),
            Err(CompilerError::Cancelled)
        );
        assert_eq!(calls.get(), 2);
        assert_eq!(exact_boundary.get(), boundary);
        assert_eq!(exact.usage().work, boundary);
        assert_eq!(exact.try_publish(), Err(CompilerError::Cancelled));

        let one_under = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: boundary - 1,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let calls = std::cell::Cell::new(0);
        let refused_boundary = std::cell::Cell::new(0);
        let error = cancel_second_membership(&one_under, &calls, &refused_boundary).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(calls.get(), 1);
        assert_eq!(refused_boundary.get(), 0);
        assert_eq!(one_under.usage().work, boundary - 1);
        assert_eq!(one_under.try_publish(), Err(error));

        let no_shell = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: 0,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let calls = std::cell::Cell::new(0);
        let no_boundary = std::cell::Cell::new(0);
        let error = cancel_second_membership(&no_shell, &calls, &no_boundary).unwrap_err();
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(calls.get(), 0);
        assert_eq!(
            no_shell.usage(),
            wizc::compiler_control::CompilerUsage::default()
        );
        assert_eq!(no_shell.try_publish(), Err(error));
    }

    #[test]
    fn transferred_query_collections_have_exact_and_cancelled_boundaries() {
        let run = |request: &CompilerRequest| {
            let mut output = Vec::new();
            let mut capacity = 0;
            append_transferred_values(request, &mut output, &mut capacity, vec![1, 2])?;
            Ok::<_, CompilerError>(output)
        };

        let measured = CompilerRequest::new(CompilerProfile::default());
        assert_eq!(run(&measured).unwrap(), [1, 2]);
        let usage = measured.usage();
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        assert_eq!(run(&exact).unwrap(), [1, 2]);
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for limits in [
            wizc::compiler_control::CompilerLimits {
                work: usage.work - 1,
                storage: usage.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            },
            wizc::compiler_control::CompilerLimits {
                work: usage.work,
                storage: usage.storage - 1,
                ..wizc::compiler_control::CompilerLimits::V1
            },
        ] {
            let request = CompilerRequest::new(limits.validate().unwrap());
            let error = run(&request).unwrap_err();
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(request.poll(), Err(error.clone()));
            assert_eq!(request.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(run(&cancelled), Err(CompilerError::Cancelled));
        assert_eq!(
            cancelled.usage(),
            wizc::compiler_control::CompilerUsage::default()
        );
    }

    fn one_code_answer(
        request: &CompilerRequest,
        prepare: impl FnOnce(&QueryAnswer<'_>) -> Result<(), QueryError>,
    ) -> Result<(), QueryError> {
        admit_scalar_collection_owner(request)?;
        let mut codes = Vec::new();
        let mut capacity = 0;
        admit_scalar_owner(request)?;
        request.push_vec(&mut codes, &mut capacity, "code")?;
        prepare_query_answer(request, QueryAnswer::Explained(codes), prepare)
    }

    fn one_explain_answer(
        request: &CompilerRequest,
        prepare: impl FnOnce(&QueryAnswer<'_>) -> Result<(), QueryError>,
    ) -> Result<(), QueryError> {
        admit_scalar_owner(request)?;
        let code = request.copy_text("not-iterable")?;
        prepare_query_answer(
            request,
            QueryAnswer::Explain {
                code,
                explanation: Some("explanation"),
            },
            prepare,
        )
    }

    #[test]
    fn explain_answer_carrier_has_exact_and_abnormal_retirement_boundaries() {
        let measured = CompilerRequest::new(CompilerProfile::default());
        one_explain_answer(&measured, |_| Ok(())).unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();

        let profile = |work, storage| {
            wizc::compiler_control::CompilerLimits {
                work,
                storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap()
        };
        let exact = CompilerRequest::new(profile(usage.work, usage.storage));
        one_explain_answer(&exact, |_| Ok(())).unwrap();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        for (work, storage) in [
            (usage.work - 1, usage.storage),
            (usage.work, usage.storage - 1),
        ] {
            let refused = CompilerRequest::new(profile(work, storage));
            let QueryError::Compiler(error) = one_explain_answer(&refused, |_| Ok(())).unwrap_err()
            else {
                panic!("one-under explain cleanup did not return a compiler refusal")
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.try_publish(), Err(error));
        }

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        admit_scalar_owner(&cancelled).unwrap();
        let code = cancelled.copy_text("not-iterable").unwrap();
        let before = cancelled.usage();
        let cancel = cancelled.cancel_handle();
        assert_eq!(
            prepare_query_answer(
                &cancelled,
                QueryAnswer::Explain {
                    code,
                    explanation: Some("explanation"),
                },
                |_| {
                    assert!(cancel.cancel());
                    Ok(())
                },
            ),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert_eq!(cancelled.usage(), before);
        assert_eq!(cancelled.try_publish(), Err(CompilerError::Cancelled));
    }

    #[test]
    fn query_answer_cleanup_has_exact_empty_error_and_one_under_boundaries() {
        let empty = CompilerRequest::new(CompilerProfile::default());
        prepare_query_answer(&empty, QueryAnswer::Explained(Vec::new()), |_| Ok(())).unwrap();
        assert_eq!(empty.usage(), Default::default());
        empty.try_publish().unwrap();

        let measured = CompilerRequest::new(CompilerProfile::default());
        one_code_answer(&measured, |_| Ok(())).unwrap();
        let usage = measured.usage();
        assert_eq!(usage.work, 5);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();

        let exact = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: usage.work,
                storage: usage.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        one_code_answer(&exact, |_| {
            Err(QueryError::Request("renderer refused".to_string()))
        })
        .unwrap_err();
        assert_eq!(exact.usage(), usage);
        exact.try_publish().unwrap();

        let one_under = CompilerRequest::new(
            wizc::compiler_control::CompilerLimits {
                work: usage.work - 1,
                storage: usage.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            }
            .validate()
            .unwrap(),
        );
        let QueryError::Compiler(error) = one_code_answer(&one_under, |_| Ok(())).unwrap_err()
        else {
            panic!("one-under cleanup did not return a compiler refusal")
        };
        assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
        assert_eq!(one_under.usage().work, usage.work - 1);
        assert_eq!(one_under.try_publish(), Err(error));
    }

    #[test]
    fn panicking_query_callback_invalidates_without_running_normal_cleanup() {
        let request = CompilerRequest::new(CompilerProfile::default());
        admit_scalar_collection_owner(&request).unwrap();
        admit_scalar_owner(&request).unwrap();
        let before = request.usage();
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prepare_query_answer(
                &request,
                QueryAnswer::Explained(vec!["code"]),
                |_| -> Result<(), QueryError> { panic!("renderer panic") },
            )
        }));
        assert!(panic.is_err());
        assert_eq!(request.usage(), before);
        assert_eq!(request.poll(), Err(CompilerError::Invalidated));
        assert_eq!(request.try_publish(), Err(CompilerError::Invalidated));
    }

    #[cfg(unix)]
    #[test]
    fn invalid_native_module_paths_use_controlled_project_materialization() {
        use std::ffi::OsString;
        use std::os::unix::ffi::OsStringExt;

        let path = PathBuf::from(OsString::from_vec(b"bad-\xff.wzi".to_vec()));
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = path_text_with_request(&request, &path).unwrap_err();
        let CompilerError::Load(load) = &error else {
            panic!("invalid native module path did not produce a load error")
        };
        assert_eq!(load.code, "invalid-module-path");
        assert_eq!(load.path, "bad-\u{fffd}.wzi");
        assert!(load.message.contains("bad-\u{fffd}.wzi"));
        assert_eq!(request.poll(), Err(error.clone()));
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn controlled_positions_keep_current_then_reverse_workspace_selection() {
        let session = |name, path, source: &str| {
            Session::from_modules(
                vec![wizc::project::analyze_source(name, path, source.to_string()).unwrap()],
                0,
            )
            .unwrap()
        };
        let first = session(
            "first",
            "./shared.wzi",
            "// \u{e9}\u{1f600}\nfn main() {}\n",
        );
        let last = session("last", "shared.wzi", "// abcdef\nfn main() {}\n");
        let other = session("other", "other.wzi", "fn main() {}\n");
        let programs = [first.view(), last.view(), other.view()];
        let request = CompilerRequest::new(CompilerProfile::default());
        for (current, column) in [(Some(0), 6), (Some(1), 9), (Some(2), 9), (None, 9)] {
            let view = WorkspaceView {
                programs: WorkspacePrograms::Prepared(&programs),
                current,
            };
            let positions = view
                .positions_with_request(&request, "./shared.wzi")
                .unwrap()
                .unwrap();
            let (_, end) = positions.utf16_span(wizc::span::Span::new(0, 9)).unwrap();
            assert_eq!(end, wizc::api::At { line: 0, column });
            assert_eq!(
                Some(end),
                view.session_of("./shared.wzi")
                    .unwrap()
                    .at_utf16("./shared.wzi", 9)
                    .unwrap()
            );
            positions.retire_with_request(&request).unwrap();
        }
        request.try_publish().unwrap();
    }

    fn resident_usage(service: &Service) -> ResidentUsage {
        let request = CompilerRequest::new(CompilerProfile::default());
        let usage = ResidentUsage::measure(
            &request,
            service
                .sessions()
                .map(|session| session.retained_input_usage_with_request(&request)),
            resident_target_text_bytes(
                &request,
                service.programs.iter().map(|program| &program.target),
            )
            .unwrap(),
            &service.buffers,
        )
        .unwrap();
        request.try_publish().unwrap();
        usage
    }

    fn one_buffer_usage(file: &str, source: &str) -> ResidentUsage {
        let mut service = Service::new();
        service.open_buffer(file, source.to_string()).unwrap();
        resident_usage(&service)
    }

    #[test]
    fn resident_service_limits_admit_exactly_each_dimension() {
        let file = "untitled:resident-exact";
        let source = "fn main() {}\n";
        let mut service = Service::new();
        service.open_buffer(file, source.to_string()).unwrap();
        let usage = one_buffer_usage(file, source);
        let exact = ServiceLimits {
            programs: usage.programs,
            program_modules: usage.program_modules,
            program_text_bytes: usage.program_text_bytes,
            buffers: usage.buffers,
            buffer_text_bytes: usage.buffer_text_bytes,
        };

        let request = CompilerRequest::new(CompilerProfile::default());
        exact
            .admit(
                &request,
                service
                    .sessions()
                    .map(|session| session.retained_input_usage_with_request(&request)),
                resident_target_text_bytes(
                    &request,
                    service.programs.iter().map(|program| &program.target),
                )
                .unwrap(),
                &service.buffers,
            )
            .unwrap();
        request.try_publish().unwrap();

        for (name, limits) in [
            (
                "program targets",
                ServiceLimits {
                    programs: exact.programs - 1,
                    ..exact
                },
            ),
            (
                "program modules",
                ServiceLimits {
                    program_modules: exact.program_modules - 1,
                    ..exact
                },
            ),
            (
                "program text bytes",
                ServiceLimits {
                    program_text_bytes: exact.program_text_bytes - 1,
                    ..exact
                },
            ),
            (
                "buffers",
                ServiceLimits {
                    buffers: exact.buffers - 1,
                    ..exact
                },
            ),
            (
                "buffer text bytes",
                ServiceLimits {
                    buffer_text_bytes: exact.buffer_text_bytes - 1,
                    ..exact
                },
            ),
        ] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let error = limits
                .admit(
                    &request,
                    service
                        .sessions()
                        .map(|session| session.retained_input_usage_with_request(&request)),
                    resident_target_text_bytes(
                        &request,
                        service.programs.iter().map(|program| &program.target),
                    )
                    .unwrap(),
                    &service.buffers,
                )
                .unwrap_err();
            assert!(error.to_string().contains(name));
        }
    }

    #[test]
    fn resident_refusal_and_panic_preserve_state_and_close_releases_capacity() {
        let first = "untitled:resident-first";
        let second = "untitled:resident-other";
        let source = "fn main() {}\n";
        let usage = one_buffer_usage(first, source);
        let limits = ServiceLimits {
            programs: usage.programs,
            program_modules: usage.program_modules,
            program_text_bytes: usage.program_text_bytes,
            buffers: usage.buffers,
            buffer_text_bytes: usage.buffer_text_bytes,
        };
        let mut service = Service::with_limits(limits);
        service.open_buffer(first, source.to_string()).unwrap();

        let request = CompilerRequest::new(CompilerProfile::default());
        let refused = service.open_buffer_prepared_with_request(
            &request,
            second,
            source.to_string(),
            || -> Result<(), QueryError> { panic!("resident refusal reached the callback") },
        );
        let refused = publish_prepared_query(&request, refused).unwrap_err();
        assert!(refused.to_string().contains("resident service state"));
        assert!(service.session_of(first).is_some());
        assert!(service.session_of(second).is_none());

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        assert!(cancelled.cancel_handle().cancel());
        assert_eq!(
            service.open_buffer_with_request(&cancelled, second, source.to_string()),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        assert!(service.session_of(first).is_some());
        assert!(service.session_of(second).is_none());

        service.close(first).unwrap();
        service.open_buffer(second, source.to_string()).unwrap();
        assert!(service.session_of(first).is_none());
        assert!(service.session_of(second).is_some());

        let roomy = ServiceLimits {
            programs: limits.programs * 2,
            program_modules: limits.program_modules * 2,
            program_text_bytes: limits.program_text_bytes * 2,
            buffers: limits.buffers * 2,
            buffer_text_bytes: limits.buffer_text_bytes * 2,
        };
        let mut panicking = Service::with_limits(roomy);
        panicking.open_buffer(first, source.to_string()).unwrap();
        let request = CompilerRequest::new(CompilerProfile::default());
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = panicking.open_buffer_prepared_with_request(
                &request,
                second,
                source.to_string(),
                || -> Result<(), QueryError> { panic!("renderer panic") },
            );
        }));
        assert!(panic.is_err());
        assert!(panicking.session_of(first).is_some());
        assert!(panicking.session_of(second).is_none());
    }

    #[test]
    fn resident_limits_count_and_rollback_spare_versions_across_edits() {
        let file = "untitled:resident-spare";
        let tiny = "fn main() {}\n";
        let small = "// small\nfn main() {}\n";
        let large = format!("// {}\nfn main() {{}}\n", "x".repeat(256));
        let tiny_usage = one_buffer_usage(file, tiny);
        let small_usage = one_buffer_usage(file, small);
        let large_usage = one_buffer_usage(file, &large);

        let mut service = Service::with_limits(ServiceLimits {
            programs: tiny_usage.programs,
            program_modules: tiny_usage.program_modules,
            program_text_bytes: tiny_usage.program_text_bytes,
            buffers: tiny_usage.buffers,
            buffer_text_bytes: u64::MAX,
        });
        service.open_buffer(file, tiny.to_string()).unwrap();
        let roots = service.programs[0].session.retained().arenas.roots;
        let refused = service.open_buffer(file, large.clone()).unwrap_err();
        assert!(refused.to_string().contains("program modules"));
        assert_eq!(resident_usage(&service), tiny_usage);
        assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

        service.limits = ServiceLimits {
            programs: 1,
            program_modules: large_usage.program_modules * 2,
            program_text_bytes: large_usage.program_text_bytes * 2,
            buffers: 1,
            buffer_text_bytes: u64::MAX,
        };

        let cancelled = CompilerRequest::new(CompilerProfile::default());
        let cancel = cancelled.cancel_handle();
        assert_eq!(
            service.open_buffer_prepared_with_request(
                &cancelled,
                file,
                large.clone(),
                || -> Result<(), QueryError> {
                    assert!(cancel.cancel());
                    Ok(())
                },
            ),
            Err(QueryError::Compiler(CompilerError::Cancelled))
        );
        drop(cancelled);
        assert_eq!(resident_usage(&service), tiny_usage);
        assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

        let panicking = CompilerRequest::new(CompilerProfile::default());
        let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ = service.open_buffer_prepared_with_request(
                &panicking,
                file,
                large.clone(),
                || -> Result<(), QueryError> { panic!("renderer panic") },
            );
        }));
        assert!(panic.is_err());
        drop(panicking);
        assert_eq!(resident_usage(&service), tiny_usage);
        assert_eq!(service.programs[0].session.retained().arenas.roots, roots);

        service.open_buffer(file, large.clone()).unwrap();
        service.open_buffer(file, small.to_string()).unwrap();
        let first_shrink = resident_usage(&service);
        let target_bytes = u64::try_from(file.len()).unwrap();
        assert_eq!(
            first_shrink.program_modules,
            large_usage.program_modules + small_usage.program_modules
        );
        assert_eq!(
            first_shrink.program_text_bytes,
            large_usage.program_text_bytes + small_usage.program_text_bytes - target_bytes
        );

        service.limits.program_modules = small_usage.program_modules + tiny_usage.program_modules;
        service.limits.program_text_bytes =
            small_usage.program_text_bytes + tiny_usage.program_text_bytes - target_bytes;
        service.open_buffer(file, tiny.to_string()).unwrap();
        let second_shrink = resident_usage(&service);
        assert_eq!(
            second_shrink.program_modules,
            service.limits.program_modules
        );
        assert_eq!(
            second_shrink.program_text_bytes,
            service.limits.program_text_bytes
        );
        assert!(second_shrink.program_text_bytes < first_shrink.program_text_bytes);
    }

    #[test]
    fn read_composition_leaves_one_publication_to_its_caller() {
        let service = Service::new();
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = service
            .read_with_request(&request, "open", &json!({ "file": "unused.wzi" }), &[])
            .unwrap_err();
        assert!(matches!(&error, QueryError::Request(_)));
        prepare_query_error(&request, error, |_| Ok(())).unwrap();
        assert!(
            service
                .read_with_request(&request, "explained", &json!({}), &[])
                .unwrap()
                .is_array()
        );
        let explained = service
            .read_with_request(&request, "explain", &json!({ "code": "unknown-name" }), &[])
            .unwrap();
        assert_eq!(explained["code"], "unknown-name");
        request.try_publish().unwrap();
        assert!(!request.cancel_handle().cancel());
        assert!(service.programs.is_empty());
    }

    #[test]
    fn query_validation_accounts_for_its_error_at_exact_limits() {
        let params = json!({});
        let validate_and_retire = |request: &CompilerRequest| {
            let error = validate_query(request, "not-a-query", &params, &[]).unwrap_err();
            let rendered = error.to_string();
            prepare_query_error(request, error, |_| Ok(()))?;
            Ok::<_, QueryError>(rendered)
        };
        let measured = CompilerRequest::new(CompilerProfile::default());
        let expected = validate_and_retire(&measured).unwrap();
        let usage = measured.usage();
        assert!(usage.work > 0);
        assert!(usage.storage > 0);
        measured.try_publish().unwrap();

        let exact_limits = wizc::compiler_control::CompilerLimits {
            work: usage.work,
            storage: usage.storage,
            ..wizc::compiler_control::CompilerLimits::V1
        };
        let exact = CompilerRequest::new(exact_limits.validate().unwrap());
        assert_eq!(validate_and_retire(&exact).unwrap(), expected);
        assert_eq!(exact.usage().work, usage.work);
        assert_eq!(exact.usage().storage, usage.storage);
        exact.try_publish().unwrap();

        for limits in [
            wizc::compiler_control::CompilerLimits {
                work: usage.work - 1,
                storage: usage.storage,
                ..wizc::compiler_control::CompilerLimits::V1
            },
            wizc::compiler_control::CompilerLimits {
                work: usage.work,
                storage: usage.storage - 1,
                ..wizc::compiler_control::CompilerLimits::V1
            },
        ] {
            let refused = CompilerRequest::new(limits.validate().unwrap());
            let error = validate_and_retire(&refused).unwrap_err();
            let QueryError::Compiler(error) = error else {
                panic!("a one-under request must stop with a compiler refusal")
            };
            assert!(matches!(error, CompilerError::BudgetExceeded { .. }));
            assert_eq!(refused.poll(), Err(error.clone()));
            assert_eq!(refused.try_publish(), Err(error));
        }
    }

    #[test]
    fn a_small_request_refuses_an_open_without_publishing_its_buffer() {
        let mut service = Service::new();
        let limits = wizc::compiler_control::CompilerLimits {
            work: 0,
            ..wizc::compiler_control::CompilerLimits::V1
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let error = service
            .open_buffer_with_request(&request, "untitled:limited", "fn main() {}".to_string())
            .unwrap_err();
        assert!(matches!(
            error,
            QueryError::Compiler(CompilerError::BudgetExceeded { .. })
        ));
        let serialized = serde_json::to_value(&error).unwrap();
        assert_eq!(serialized["code"], "compiler-budget-exceeded");
        assert_eq!(serialized["limits"]["work"], 0);
        assert!(service.buffers.is_empty());
        assert!(service.programs.is_empty());
        assert_eq!(service.current, None);
        let QueryError::Compiler(error) = error else {
            unreachable!()
        };
        assert_eq!(request.try_publish(), Err(error));
        service
            .open_buffer("untitled:limited", "fn main() {}".to_string())
            .unwrap();
        assert_eq!(service.programs.len(), 1);
    }

    #[test]
    fn cancellation_at_catalogue_open_admission_preserves_service_capacity_and_state() {
        let root = scratch("cancelled-catalogue-open");
        let file = root.join("main.wzi");
        write(&file, "fn main() {}\n");
        let mut service = Service::new();
        let program_capacity = service.programs.capacity();
        let buffer_capacity = service.buffers.capacity();
        let request = CompilerRequest::new(CompilerProfile::default());
        let cancel = request.cancel_handle();

        let result = service.call_prepared_with_request(
            &request,
            "open",
            &json!({ "file": file }),
            &[],
            |answer| {
                assert!(matches!(answer, QueryAnswer::Files { .. }));
                assert!(cancel.cancel());
                Ok(())
            },
        );

        assert_eq!(result, Err(QueryError::Compiler(CompilerError::Cancelled)));
        assert!(service.programs.is_empty());
        assert!(service.buffers.is_empty());
        assert_eq!(service.programs.capacity(), program_capacity);
        assert_eq!(service.buffers.capacity(), buffer_capacity);
        assert_eq!(service.current, None);
        assert_eq!(request.try_publish(), Err(CompilerError::Cancelled));
    }

    /// A service that has answered many buffers must own no more than one that
    /// is open: what it retains follows the client, not the history.
    #[test]
    fn repeated_buffer_cycles_leave_no_program_or_buffer_behind() {
        let source = |value: usize| format!("fn main() -> Int {{ {value} }}\n");
        let mut service = Service::new();
        for round in 0..400 {
            let file = format!("untitled:cycle{}.wzi", round % 8);
            service
                .open_buffer(&file, source(round))
                .expect("the buffer opens");
            assert_eq!(service.programs.len(), 1, "round {round}");
            assert_eq!(service.buffers.len(), 1, "round {round}");
            service
                .open_buffer(&file, source(round + 1))
                .expect("the buffer changes");
            service.close(&file).expect("the buffer closes");
            assert!(service.programs.is_empty(), "round {round}");
            assert!(service.buffers.is_empty(), "round {round}");
        }
        assert_eq!(service.current, None);
    }

    #[test]
    fn a_virtual_target_never_fabricates_a_missing_buffer() {
        let target = ProgramTarget::Virtual("untitled:missing.wzi".to_string());
        let request = CompilerRequest::new(CompilerProfile::default());
        let error = match target.load_confined(&request, &[], None) {
            Ok(_) => panic!("a virtual document exists only while its buffer does"),
            Err(error) => error,
        };
        assert_eq!(error.code(), "missing-buffer");
        assert_eq!(request.poll(), Ok(()));
        prepare_query_error(&request, QueryError::Compiler(error), |_| Ok(())).unwrap();
        request.try_publish().unwrap();
    }

    #[test]
    fn a_virtual_target_loads_through_the_standalone_buffer_boundary() {
        let file = "untitled:live.wzi";
        let source = "fn main() -> Int { 42 }\n";
        let target = ProgramTarget::Virtual(file.to_string());
        let sources = [(file.to_string(), source.to_string())];
        let request = CompilerRequest::new(CompilerProfile::default());
        let session = target
            .load_confined(&request, &sources, None)
            .expect("the live buffer loads");
        assert_eq!(session.entry, 0);
        assert_eq!(session.modules[0].name, "buffer");
        assert_eq!(session.modules[0].path, file);
        assert_eq!(session.modules[0].source, source);
        request.try_publish().unwrap();
    }

    #[test]
    fn a_shared_buffer_updates_every_program_that_imports_it() {
        let root = scratch("shared");
        let shared = root.join("shared.wzi");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        write(&shared, "pub fn value() -> Int { 1 }\n");
        let entry = "import shared\n\nfn main() -> Int { shared.value() }\n";
        write(&first, entry);
        write(&second, entry);

        let mut service = Service::new();
        open(&mut service, &first);
        open(&mut service, &second);
        assert_eq!(service.sessions().count(), 2);

        let edited = "pub fn value() -> Int { 2 }\n";
        service
            .call(
                "edit",
                &json!({ "file": shared.to_string_lossy(), "source": edited }),
            )
            .expect("shared edit");
        assert!(
            service.sessions().all(|session| {
                session.source(&shared.to_string_lossy()).unwrap() == Some(edited)
            })
        );

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn editing_an_entry_rebuilds_its_import_graph_from_open_buffers() {
        let root = scratch("imports");
        let main = root.join("main.wzi");
        let extra = root.join("extra.wzi");
        write(&main, "fn main() {}\n");

        let mut service = Service::new();
        open(&mut service, &main);
        service
            .open_buffer(
                &extra.to_string_lossy(),
                "pub fn value() -> Int { 2 }\n".to_string(),
            )
            .expect("extra buffer opens");
        service
            .call(
                "edit",
                &json!({
                    "file": main.to_string_lossy(),
                    "source": "import extra\n\nfn main() { let _ = extra.value() }\n",
                }),
            )
            .expect("entry edit");

        let session = service
            .session_of(&main.to_string_lossy())
            .expect("entry session");
        assert!(
            session
                .index_of(&extra.to_string_lossy())
                .unwrap()
                .is_some()
        );
        assert!(
            session.diagnostics().unwrap().is_empty(),
            "{:?}",
            session.diagnostics().unwrap()
        );

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn closing_a_shared_buffer_restores_disk_in_every_program() {
        let root = scratch("close");
        let shared = root.join("shared.wzi");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        let saved = "pub fn value() -> Int { 1 }\n";
        write(&shared, saved);
        let entry = "import shared\n\nfn main() -> Int { shared.value() }\n";
        write(&first, entry);
        write(&second, entry);

        let mut service = Service::new();
        open(&mut service, &first);
        open(&mut service, &second);
        service
            .open_buffer(
                &shared.to_string_lossy(),
                "pub fn value() -> Int { 9 }\n".to_string(),
            )
            .expect("shared buffer opens");
        service
            .close(&shared.to_string_lossy())
            .expect("shared buffer closes");

        assert!(
            service.sessions().all(|session| {
                session.source(&shared.to_string_lossy()).unwrap() == Some(saved)
            })
        );
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn an_open_import_survives_the_loose_entry_that_first_covered_it() {
        let root = scratch("open-import-anchor");
        let main = root.join("main.wzi");
        let imported = root.join("numbers.wzi");
        write(&imported, "pub fn value() -> Int { 1 }\n");
        write(
            &main,
            "import numbers\n\nfn main() { let _ = numbers.value() }\n",
        );

        let mut service = Service::new();
        open(&mut service, &main);
        let imported_source = "pub fn value() -> Int { 2 }\n";
        service
            .open_buffer(&imported.to_string_lossy(), imported_source.to_string())
            .expect("import buffer opens");
        assert_eq!(
            service.sessions().count(),
            2,
            "the open tab has a fallback target"
        );

        service
            .close(&main.to_string_lossy())
            .expect("entry buffer closes");
        let remaining = service
            .session_of(&imported.to_string_lossy())
            .expect("the imported tab remains queryable");
        assert_eq!(
            remaining.source(&imported.to_string_lossy()).unwrap(),
            Some(imported_source)
        );
        assert_eq!(service.sessions().count(), 1);
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn an_unsaved_project_module_appears_and_disappears_with_its_buffer() {
        let root = scratch("project-buffer");
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("source directory");
        write(&src.join("main.wzi"), "fn main() {}\n");
        let draft = src.join("draft.wzi");

        let mut service = Service::new();
        service
            .call("open", &json!({ "root": root.to_string_lossy() }))
            .expect("project opens");
        service
            .open_buffer(
                &draft.to_string_lossy(),
                "pub fn value() -> Int { 1 }\n".to_string(),
            )
            .expect("draft buffer opens");
        assert!(service.session_of(&draft.to_string_lossy()).is_some());

        service
            .close(&draft.to_string_lossy())
            .expect("draft buffer closes");
        assert!(service.session_of(&draft.to_string_lossy()).is_none());
        assert_eq!(service.sessions().count(), 1, "the project remains open");

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn project_buffer_edits_keep_the_session_query_cache() {
        let root = scratch("incremental-project");
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("source directory");
        let main = src.join("main.wzi");
        let helper = src.join("helper.wzi");
        let before = "import helper\n\nfn main() { let _ = helper.value() }\n";
        let after = "import helper\n\nfn main() { let _ = helper.value() + 1 }\n";
        write(&main, before);
        write(&helper, "pub fn value() -> Int { 1 }\n");

        let mut service = Service::new();
        service
            .call("open", &json!({ "root": root.to_string_lossy() }))
            .expect("project opens");
        let opened = service
            .session_of(&main.to_string_lossy())
            .expect("project session")
            .query_counts();

        service
            .open_buffer(&main.to_string_lossy(), before.to_string())
            .expect("no-op buffer update");
        assert_eq!(
            service
                .session_of(&main.to_string_lossy())
                .expect("project session")
                .query_counts(),
            opened
        );

        service
            .open_buffer(&main.to_string_lossy(), after.to_string())
            .expect("buffer update");
        let changed = service
            .session_of(&main.to_string_lossy())
            .expect("project session")
            .query_counts();
        assert_eq!(changed.lex - opened.lex, 1);
        assert_eq!(changed.parse - opened.parse, 1);
        assert_eq!(changed.lower - opened.lower, 1);
        assert_eq!(changed.analyze - opened.analyze, 1);
        assert_eq!(changed.check - opened.check, 1);

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn a_project_supersedes_loose_entries_it_already_contains() {
        let root = scratch("project-supersedes-loose");
        let src = root.join("src");
        std::fs::create_dir_all(&src).expect("source directory");
        let main = src.join("main.wzi");
        write(&main, "fn main() {}\n");

        let mut service = Service::new();
        open(&mut service, &main);
        assert_eq!(service.sessions().count(), 1);
        service
            .call("open", &json!({ "root": root.to_string_lossy() }))
            .expect("project opens");

        assert_eq!(
            service.sessions().count(),
            1,
            "the richer project session replaces its loose subset"
        );
        assert!(service.session_of(&main.to_string_lossy()).is_some());
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn a_failed_reload_rolls_back_the_buffer_and_the_session() {
        let root = scratch("failed-reload");
        let src = root.join("src");
        let tests = root.join("tests");
        std::fs::create_dir_all(&src).expect("source directory");
        std::fs::create_dir_all(&tests).expect("test directory");
        let main = src.join("main.wzi");
        let duplicate = tests.join("main.wzi");
        let saved = "fn main() -> Int { 1 }\n";
        write(&main, saved);

        let mut service = Service::new();
        service
            .call("open", &json!({ "root": root.to_string_lossy() }))
            .expect("project opens");
        let error = service
            .open_buffer(&duplicate.to_string_lossy(), "fn main() {}\n".to_string())
            .expect_err("duplicate module must refuse the reload");
        assert!(
            error
                .to_string()
                .contains("two files are both module `main`"),
            "{error}"
        );
        assert!(service.session_of(&duplicate.to_string_lossy()).is_none());
        assert_eq!(
            service
                .session_of(&main.to_string_lossy())
                .and_then(|session| session.source(&main.to_string_lossy()).unwrap()),
            Some(saved)
        );

        service
            .open_buffer(
                &main.to_string_lossy(),
                "fn main() -> Int { 2 }\n".to_string(),
            )
            .expect("the rejected buffer was rolled back");
        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[cfg(unix)]
    #[test]
    fn a_confined_reload_cannot_follow_a_replaced_project_path() {
        use std::os::unix::fs::symlink;

        let confinement = scratch("confined-reload");
        let project = confinement.join("project");
        let saved_project = confinement.join("saved-project");
        let src = project.join("src");
        std::fs::create_dir_all(&src).expect("source directory");
        let main = src.join("main.wzi");
        write(&main, "fn main() {}\n");

        let outside = scratch("outside-reload");
        let outside_src = outside.join("src");
        std::fs::create_dir_all(&outside_src).expect("outside source directory");
        let secret = outside_src.join("secret.wzi");
        write(&secret, "pub fn sentinel() -> Int { 8675309 }\n");

        let mut service = confined(&confinement);
        service
            .call("open", &json!({ "root": project.to_string_lossy() }))
            .expect("project opens");

        std::fs::rename(&project, &saved_project).expect("move admitted project");
        symlink(&outside, &project).expect("replace project with outside link");
        let new_module = project.join("src/new_module.wzi");
        let error = service
            .call(
                "edit",
                &json!({
                    "file": new_module.to_string_lossy(),
                    "source": "pub fn value() -> Int { 1 }\n",
                }),
            )
            .expect_err("capability-relative reload refuses the outside link");
        assert!(
            error.to_string().contains("cannot read") || error.to_string().contains("outside"),
            "{error}"
        );
        assert!(service.session_of(&secret.to_string_lossy()).is_none());
        assert!(
            service
                .call("format", &json!({ "file": "secret" }))
                .expect_err("outside module was never published")
                .to_string()
                .contains("not open")
        );

        std::fs::remove_file(&project).expect("remove replacement link");
        std::fs::remove_dir_all(confinement).expect("remove confinement directory");
        std::fs::remove_dir_all(outside).expect("remove outside directory");
    }

    #[cfg(unix)]
    #[test]
    fn a_confined_service_keeps_the_root_it_opened() {
        use std::os::unix::fs::symlink;

        let parent = scratch("retained-root");
        let root = parent.join("root");
        let retained = parent.join("retained");
        std::fs::create_dir_all(&root).expect("root directory");
        write(&root.join("main.wzi"), "fn main() -> Int { 1 }\n");

        let outside = scratch("replacement-root");
        write(&outside.join("main.wzi"), "fn main() -> Int { 8675309 }\n");

        let mut service = confined(&root);
        std::fs::rename(&root, &retained).expect("rename opened root");
        symlink(&outside, &root).expect("replace named root");
        service
            .call(
                "open",
                &json!({ "file": root.join("main.wzi").to_string_lossy() }),
            )
            .expect("retained root remains readable");
        assert_eq!(
            service
                .session_of(&root.join("main.wzi").to_string_lossy())
                .and_then(|session| {
                    session
                        .source(&root.join("main.wzi").to_string_lossy())
                        .unwrap()
                }),
            Some("fn main() -> Int { 1 }\n")
        );

        std::fs::remove_file(&root).expect("remove replacement link");
        std::fs::remove_dir_all(parent).expect("remove parent directory");
        std::fs::remove_dir_all(outside).expect("remove outside directory");
    }

    #[cfg(unix)]
    #[test]
    fn confined_relative_links_stay_usable_but_absolute_links_are_refused() {
        use std::os::unix::fs::symlink;

        let root = scratch("confined-links");
        let real = root.join("real");
        std::fs::create_dir_all(&real).expect("real directory");
        write(&real.join("main.wzi"), "fn main() {}\n");
        let relative = root.join("relative");
        let absolute = root.join("absolute");
        symlink("real", &relative).expect("relative in-root link");
        symlink(&real, &absolute).expect("absolute in-root link");

        let mut service = confined(&root);
        service
            .call(
                "open",
                &json!({ "file": relative.join("main.wzi").to_string_lossy() }),
            )
            .expect("relative in-root link opens");
        assert!(
            service
                .call(
                    "open",
                    &json!({ "file": absolute.join("main.wzi").to_string_lossy() }),
                )
                .is_err(),
            "absolute links carry ambient-root meaning and are refused"
        );

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn a_failed_loose_graph_reload_does_not_publish_a_revision() {
        let root = scratch("failed-loose-graph-reload");
        let src = root.join("src");
        let tests = root.join("tests");
        std::fs::create_dir_all(&src).expect("source directory");
        std::fs::create_dir_all(&tests).expect("test directory");
        let entry = tests.join("entry.wzi");
        let original = "fn main() {}\n";
        write(&entry, original);
        write(&src.join("extra.wzi"), "pub fn value() -> Int { 1 }\n");
        write(&tests.join("extra.wzi"), "pub fn value() -> Int { 2 }\n");

        let mut service = Service::new();
        open(&mut service, &entry);
        let before = service
            .session_of(&entry.to_string_lossy())
            .expect("loose session");
        let revision = before.revision(&entry.to_string_lossy()).unwrap();
        let counts = before.query_counts();
        let files = before.files().unwrap();
        let diagnostics = serde_json::to_value(before.diagnostics().unwrap()).expect("diagnostics");
        let rename = before
            .rename(&entry.to_string_lossy(), 3, "start")
            .expect_err("loose programs do not promise project rename");

        let error = service
            .call(
                "edit",
                &json!({
                    "file": entry.to_string_lossy(),
                    "source": "import extra\n\nfn main() { let _ = extra.value() }\n",
                }),
            )
            .expect_err("ambiguous import must refuse the graph reload");
        assert!(
            error
                .to_string()
                .contains("two files are both module `extra`"),
            "{error}"
        );

        let after = service
            .session_of(&entry.to_string_lossy())
            .expect("original loose session remains");
        assert_eq!(
            after.source(&entry.to_string_lossy()).unwrap(),
            Some(original)
        );
        assert_eq!(after.revision(&entry.to_string_lossy()).unwrap(), revision);
        assert_eq!(after.query_counts(), counts);
        assert_eq!(after.files().unwrap(), files);
        assert_eq!(
            serde_json::to_value(after.diagnostics().unwrap()).expect("diagnostics"),
            diagnostics
        );
        let after_rename = after
            .rename(&entry.to_string_lossy(), 3, "start")
            .expect_err("rename contract remains unchanged");
        let (
            wizc::api::RenameError::Rejected(rename),
            wizc::api::RenameError::Rejected(after_rename),
        ) = (rename, after_rename)
        else {
            panic!("both rename refusals remain semantic");
        };
        assert_eq!(after_rename.code, rename.code);
        assert_eq!(after_rename.message, rename.message);

        std::fs::remove_dir_all(root).expect("remove scratch directory");
    }

    #[test]
    fn authority_transition_preserves_service_state_on_callback_failure_and_cancellation() {
        let before = "pub fn answer() -> Int { 1 }\n";
        let file = crate::serve::tests::scratch("query_authority_transition.wzi", before);
        let params = json!({"file":file,"source":"pub fn answer() -> Int { 2 }\n","expectedRevision":0,"beforeLine":0,"beforeColumn":7,"afterLine":0,"afterColumn":7});
        let mut service = Service::new();
        service.call("open", &json!({"file":file})).unwrap();
        let current = service.current;
        let buffers = service.buffers.clone();
        let retained = service.programs[0].session.retained();
        for failure in ["ordinary", "cancel", "allocation", "panic"] {
            let request = CompilerRequest::new(CompilerProfile::default());
            let callback = std::panic::AssertUnwindSafe(|| {
                service.call_prepared_with_request(
                    &request,
                    "authorityTransition",
                    &params,
                    &[],
                    |_| match failure {
                        "ordinary" => Err(QueryError::Request("serialization refused".into())),
                        "cancel" => {
                            request.cancel_handle().cancel();
                            Ok(())
                        }
                        "allocation" => Err(request.fail(CompilerError::AllocationFailed).into()),
                        _ => panic!("serializer panic"),
                    },
                )
            });
            let result = std::panic::catch_unwind(callback);
            match failure {
                "panic" => assert!(result.is_err()),
                "cancel" => assert_eq!(
                    result.unwrap(),
                    Err(QueryError::Compiler(CompilerError::Cancelled))
                ),
                "allocation" => assert_eq!(
                    result.unwrap(),
                    Err(QueryError::Compiler(CompilerError::AllocationFailed))
                ),
                _ => assert!(matches!(result.unwrap(), Err(QueryError::Request(_)))),
            }
            assert_eq!(service.current, current);
            assert_eq!(service.buffers, buffers);
            let session = &service.programs[0].session;
            assert_eq!(session.revision(&file).unwrap(), Some(0));
            assert_eq!(session.source(&file).unwrap(), Some(before));
            assert_eq!(session.retained().semantic, retained.semantic);
            assert!(service.call("effects", &json!({})).unwrap().is_array());
        }
        assert_eq!(
            service.call("authorityTransition", &params).unwrap()["overall"],
            "noChange"
        );
        let mut extra = params.clone();
        extra["ignored"] = json!(true);
        assert!(
            service
                .call("authorityTransition", &extra)
                .unwrap_err()
                .to_string()
                .contains("no `ignored` parameter")
        );
        let mut absent = params;
        absent.as_object_mut().unwrap().remove("expectedRevision");
        assert!(
            service
                .call("authorityTransition", &absent)
                .unwrap_err()
                .to_string()
                .contains("needs `expectedRevision`")
        );
    }

    #[test]
    fn the_query_table_is_the_runtime_parameter_contract() {
        let mut names = HashSet::new();
        let mut kinds = HashSet::new();
        for query in QUERIES {
            assert!(names.insert(query.name), "duplicate query `{}`", query.name);
            assert!(kinds.insert(query.kind), "duplicate query dispatcher");
            let mut params = HashSet::new();
            for (index, param) in query.params.iter().enumerate() {
                assert!(
                    params.insert(param.name),
                    "duplicate `{}` parameter on `{}`",
                    param.name,
                    query.name
                );
                if let ParamRule::ExactlyOne(group) = param.rule
                    && !query.params[..index]
                        .iter()
                        .any(|earlier| earlier.rule == ParamRule::ExactlyOne(group))
                {
                    assert!(
                        query
                            .params
                            .iter()
                            .filter(|member| member.rule == ParamRule::ExactlyOne(group))
                            .count()
                            > 1,
                        "exclusive group `{group}` on `{}` has no alternative",
                        query.name
                    );
                }
            }
        }

        let mut service = Service::new();
        assert_eq!(
            service
                .call("diagnostics", &json!([]))
                .unwrap_err()
                .to_string(),
            "`diagnostics` parameters must be an object"
        );
        assert_eq!(
            service
                .call("diagnostics", &json!({ "surprise": true }))
                .unwrap_err()
                .to_string(),
            "`diagnostics` has no `surprise` parameter"
        );
        assert_eq!(
            service
                .call("typeAt", &json!({ "file": "x", "line": 0 }))
                .unwrap_err()
                .to_string(),
            "`typeAt` needs `column`"
        );
        assert_eq!(
            service
                .call("open", &json!({ "file": "x", "root": "y" }))
                .unwrap_err()
                .to_string(),
            "open needs exactly one of `file` or `root`"
        );
        assert_eq!(
            service.call("open", &json!({})).unwrap_err().to_string(),
            "open needs exactly one of `file` or `root`"
        );
        assert_eq!(
            service
                .call("typeAt", &json!({ "file": "x", "line": -1, "column": 0 }),)
                .unwrap_err()
                .to_string(),
            "`typeAt` parameter `line` must be a non-negative integer"
        );
        assert_eq!(
            service
                .call("format", &json!({ "file": 7 }))
                .unwrap_err()
                .to_string(),
            "`format` parameter `file` must be a string"
        );
    }
}
