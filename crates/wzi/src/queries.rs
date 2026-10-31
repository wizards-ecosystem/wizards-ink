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

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::Serialize;
use serde_json::Value;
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
#[path = "queries/tests.rs"]
mod tests;
