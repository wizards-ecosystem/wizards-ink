//! The compiler-question catalogue shared by the plain service and MCP.
//!
//! The CLI, JSON-RPC service, LSP server, and MCP server are thin clients of one
//! compiler query engine ([docs/design/compiler-architecture.md]). The service
//! and MCP literally share this catalogue. LSP maps the editor operations it
//! supports through [`Service`], rather than exposing every catalogue entry.
//!
//! Catalogued `members` answers with a list, so "no member access" and "no
//! candidates" both answer `[]`; LSP asks [`Service::member_context_with_request`], which
//! keeps them apart. Widening the wire answer is an [ADR-0110] schema change.

#[cfg(test)]
use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use wizc::api::{FileDiagnostic, ProgramView, Session, SourcePositions};
#[cfg(test)]
use wizc::compiler_control::CompilerProfile;
use wizc::compiler_control::{CompilerError, CompilerRequest};

#[path = "queries/edit.rs"]
mod edit;
use edit::BufferChange;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum QueryError {
    Request(String),
    Compiler(CompilerError),
}

impl From<String> for QueryError {
    fn from(message: String) -> Self {
        Self::Request(message)
    }
}

impl From<&str> for QueryError {
    fn from(message: &str) -> Self {
        Self::Request(message.to_string())
    }
}

impl From<CompilerError> for QueryError {
    fn from(error: CompilerError) -> Self {
        Self::Compiler(error)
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
    root: Option<wizc::project::ConfinedSourceRoot>,
}

struct OpenProgram {
    target: ProgramTarget,
    session: Session,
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

    fn find(self, file: &str) -> Option<usize> {
        self.current
            .filter(|index| {
                self.get(*index)
                    .is_some_and(|program| program.index_of(file).is_some())
            })
            .or_else(|| {
                (0..self.len()).rposition(|index| {
                    self.get(index)
                        .is_some_and(|program| program.index_of(file).is_some())
                })
            })
    }

    pub(crate) fn session_of(self, file: &str) -> Option<ProgramView<'a>> {
        self.get(self.find(file)?)
    }

    pub(crate) fn positions_with_request<'r>(
        self,
        request: &'r CompilerRequest,
        file: &str,
    ) -> Result<Option<SourcePositions<'r>>, QueryError> {
        request.poll()?;
        if let Some(program) = self.current.and_then(|index| self.get(index))
            && let Some(positions) = program.positions_with_request(request, file)?
        {
            return Ok(Some(positions));
        }
        for index in (0..self.len()).rev() {
            request.poll()?;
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

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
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
    Effects,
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
        kind: QueryKind::Effects,
        name: "effects",
        summary: "What every function in the program can do.",
        params: &[],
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
        }
    }

    /// A service that opens nothing outside `root`: an agent is steered by
    /// what it reads, and `format` returns the whole text of any file.
    pub fn confined(root: &Path) -> Result<Service, String> {
        let root = wizc::project::ConfinedSourceRoot::open(root)
            .map_err(|error| format!("cannot confine to `{}`: {error}", root.display()))?;
        Ok(Service {
            root: Some(root),
            ..Service::new()
        })
    }

    fn admit(&self, path: &Path) -> Result<(), String> {
        let Some(root) = &self.root else {
            return Ok(());
        };
        root.admit(path).map_err(|error| error.message)
    }

    fn load_target(
        &self,
        request: &CompilerRequest,
        target: &ProgramTarget,
    ) -> Result<Session, CompilerError> {
        target.load_confined(request, &self.buffers, self.root.as_ref())
    }

    /// The session that knows a file, if any.
    pub fn session_of(&self, file: &str) -> Option<&Session> {
        self.find(file).map(|index| &self.programs[index].session)
    }

    pub(crate) fn view(&self) -> WorkspaceView<'_> {
        WorkspaceView {
            programs: WorkspacePrograms::Published(&self.programs),
            current: self.current,
        }
    }

    pub(crate) fn member_context_with_request(
        &self,
        request: &CompilerRequest,
        file: &str,
        offset: u32,
    ) -> Result<Option<Vec<wizc::api::Symbol>>, QueryError> {
        request.poll()?;
        Ok(self
            .for_file(file)?
            .member_context_with_request(request, file, offset)?)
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
        self.open_buffer_with_request(&request, file, source)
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
                file: file.to_string(),
                source,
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
        self.close_with_request(&request, file)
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
            BufferChange::Close {
                file: file.to_string(),
            },
            prepare,
        )
    }

    fn find(&self, file: &str) -> Option<usize> {
        self.view().find(file)
    }

    fn affected(&self, file: &str) -> Vec<usize> {
        self.programs
            .iter()
            .enumerate()
            .filter_map(|(index, program)| program.affects(file).then_some(index))
            .collect()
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
        if transport_params.is_empty() {
            self.call_with_request(&request, method, params)
        } else {
            self.call_prepared_with_request(&request, method, params, transport_params, Ok)
        }
    }

    #[cfg(test)]
    pub(crate) fn call_with_request(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
    ) -> Result<Value, QueryError> {
        self.call_prepared_with_request(request, method, params, &[], Ok)
    }

    pub(crate) fn call_prepared_with_request<R>(
        &mut self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
        prepare: impl FnOnce(Value) -> Result<R, QueryError>,
    ) -> Result<R, QueryError> {
        request.poll()?;
        let kind = validate_query(method, params, transport_params)?;
        match kind {
            QueryKind::Open => {
                // Opening a file that is already covered is a no-op, not a
                // second copy that `edit` will never reach.
                if let Some(file) = params.get("file").and_then(Value::as_str)
                    && let Some(index) = self.find(file)
                {
                    let response =
                        prepare(json!({ "files": self.programs[index].session.files() }))?;
                    request.try_publish()?;
                    self.current = Some(index);
                    return Ok(response);
                }
                let target = if let Some(file) = params.get("file") {
                    ProgramTarget::File(PathBuf::from(value_text(file, "file")?))
                } else if let Some(root) = params.get("root") {
                    ProgramTarget::Project(PathBuf::from(value_text(root, "root")?))
                } else {
                    return Err("open needs exactly one of `file` or `root`".into());
                };
                match &target {
                    ProgramTarget::File(path) | ProgramTarget::Project(path) => self.admit(path)?,
                    ProgramTarget::Virtual(_) => {}
                }
                if let Some(index) = self
                    .programs
                    .iter()
                    .position(|program| program.target.same_as(&target))
                {
                    let response =
                        prepare(json!({ "files": self.programs[index].session.files() }))?;
                    request.try_publish()?;
                    self.current = Some(index);
                    return Ok(response);
                }
                let session = self.load_target(request, &target)?;
                let files = session.files();
                let retained: Vec<_> = self
                    .programs
                    .iter()
                    .map(|program| match (&target, &program.target) {
                        (ProgramTarget::Project(_), ProgramTarget::File(entry)) => {
                            session.index_of(&entry.to_string_lossy()).is_none()
                        }
                        _ => true,
                    })
                    .collect();
                let mut capacity = 0;
                let required = self.programs.len() + 1;
                request.reserve_vec(&mut self.programs, &mut capacity, required)?;
                let response = prepare(json!({ "files": files }))?;
                request.try_publish()?;
                let mut retained = retained.into_iter();
                self.programs
                    .retain(|_| retained.next().expect("prepared membership"));
                self.programs.push(OpenProgram { target, session });
                self.current = Some(self.programs.len() - 1);
                Ok(response)
            }
            QueryKind::Edit => {
                let file = value_text(params.get("file").ok_or("edit needs `file`")?, "file")?;
                let source =
                    value_text(params.get("source").ok_or("edit needs `source`")?, "source")?;
                self.change_buffer_prepared_with_request(
                    request,
                    BufferChange::Edit {
                        file: file.to_string(),
                        source: source.to_string(),
                    },
                    || prepare(json!({ "ok": true })),
                )
            }
            kind => {
                let value = self.read_query(request, kind, params)?;
                let response = prepare(value)?;
                request.try_publish()?;
                Ok(response)
            }
        }
    }

    pub(crate) fn read_with_request(
        &self,
        request: &CompilerRequest,
        method: &str,
        params: &Value,
        transport_params: &[&str],
    ) -> Result<Value, QueryError> {
        request.poll()?;
        let kind = validate_query(method, params, transport_params)?;
        self.read_query(request, kind, params)
    }

    fn read_query(
        &self,
        request: &CompilerRequest,
        kind: QueryKind,
        params: &Value,
    ) -> Result<Value, QueryError> {
        match kind {
            QueryKind::Open | QueryKind::Edit => {
                Err("a read-only query cannot open or edit a program".into())
            }
            QueryKind::Diagnostics => {
                self.any_open()?;
                Ok(json!(self.view().diagnostics(request)?))
            }
            QueryKind::TypeAt => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!({ "type": session.type_at(&file, offset) }))
            }
            QueryKind::ExpectedType => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(
                    json!({ "expected_type": session.expected_type_with_request(request, &file, offset)? }),
                )
            }
            QueryKind::AllowedEffects => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!({ "allowed_effects": session.allowed_effects(&file, offset) }))
            }
            QueryKind::Symbols => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.symbols(&file, offset)))
            }
            QueryKind::Members => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.members_with_request(request, &file, offset)?))
            }
            QueryKind::Hover => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.hover(&file, offset)))
            }
            QueryKind::Definition => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.definition(&file, offset)))
            }
            QueryKind::Rename => {
                let (file, offset) = self.position(params)?;
                let new_name = value_text(
                    params.get("new_name").ok_or("rename needs `new_name`")?,
                    "new_name",
                )?;
                let session = self.for_file(&file)?;
                session
                    .rename_with_request(request, &file, offset, new_name)
                    .map(|change| json!(change))
                    .map_err(|failure| match failure {
                        wizc::api::RenameError::Rejected(failure) => {
                            QueryError::Request(format!("{}: {}", failure.code, failure.message))
                        }
                        wizc::api::RenameError::Compiler(error) => QueryError::Compiler(error),
                    })
            }
            QueryKind::Holes => {
                self.any_open()?;
                let mut all = Vec::new();
                for session in self.sessions() {
                    all.extend(session.holes());
                }
                Ok(json!(all))
            }
            QueryKind::Fits => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.fits_with_request(request, &file, offset)?))
            }
            QueryKind::ContextFor => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(
                    session.context_for_with_request(request, &file, offset)?
                ))
            }
            QueryKind::Effects => {
                self.any_open()?;
                let mut all = Vec::new();
                for session in self.sessions() {
                    all.extend(session.effects());
                }
                Ok(json!(all))
            }
            QueryKind::Format => {
                let file = value_text(params.get("file").ok_or("format needs `file`")?, "file")?;
                let session = self.for_file(file)?;
                match session.format_with_request(request, file) {
                    Ok(Some(text)) => Ok(json!({ "text": text })),
                    Err(wizc::fmt::FormatError::Diagnostics(diagnostics)) => {
                        Ok(json!({ "diagnostics": diagnostics }))
                    }
                    Err(wizc::fmt::FormatError::Compiler(error)) => Err(error.into()),
                    Ok(None) => Err(format!("`{file}` is not open").into()),
                }
            }
            QueryKind::Explain => {
                let code = value_text(params.get("code").ok_or("explain needs `code`")?, "code")?;
                Ok(json!({
                    "code": code,
                    "explanation": wizc::explain::explain(code),
                }))
            }
            QueryKind::Explained => Ok(json!(wizc::explain::explained())),
            QueryKind::Sarif => {
                self.any_open()?;
                let mut found = Vec::new();
                let mut sources = Vec::new();
                for session in self.sessions() {
                    found.extend(session.diagnostics());
                    for module in &session.modules {
                        sources.push((module.path.clone(), module.source.clone()));
                    }
                }
                Ok(wizc::api::sarif(&found, &sources))
            }
        }
    }

    fn any_open(&self) -> Result<(), String> {
        if self.programs.is_empty() {
            return Err("no program is open: call `open` first".to_string());
        }
        Ok(())
    }

    fn for_file(&self, file: &str) -> Result<&Session, String> {
        self.any_open()?;
        self.session_of(file)
            .ok_or_else(|| format!("`{file}` is not open"))
    }

    /// A file and an offset from an editor's line and column.
    pub fn position(&self, params: &Value) -> Result<(String, u32), String> {
        let file =
            value_text(params.get("file").ok_or("this query needs `file`")?, "file")?.to_string();
        let line = number(params.get("line").ok_or("this query needs `line`")?, "line")?;
        let column = number(
            params.get("column").ok_or("this query needs `column`")?,
            "column",
        )?;
        let session = self.for_file(&file)?;
        let offset = session
            .offset_of(&file, line, column)
            .ok_or_else(|| format!("{file}:{line}:{column} is not in the file"))?;
        Ok((file, offset))
    }
}

impl OpenProgram {
    fn affects(&self, file: &str) -> bool {
        self.session.index_of(file).is_some() || self.target.covers(file)
    }
}

impl ProgramTarget {
    fn load_confined(
        &self,
        request: &CompilerRequest,
        sources: &[(String, String)],
        confined: Option<&wizc::project::ConfinedSourceRoot>,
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
                None => Session::open_project_with_sources_with_request(request, project, sources),
            },
            ProgramTarget::Virtual(file) => {
                let source = sources
                    .iter()
                    .find(|(open, _)| wizc::project::same_file(open, file))
                    .map(|(_, source)| source.clone())
                    .ok_or_else(|| wizc::project::LoadError {
                        code: "missing-buffer",
                        path: file.clone(),
                        message: format!("virtual document `{file}` has no open buffer"),
                    })?;
                virtual_session(request, file, source)
            }
        }
    }

    fn is_document(&self, file: &str) -> bool {
        match self {
            ProgramTarget::File(entry) => wizc::project::same_file(&entry.to_string_lossy(), file),
            ProgramTarget::Virtual(open) => wizc::project::same_file(open, file),
            ProgramTarget::Project(_) => false,
        }
    }

    fn covers(&self, file: &str) -> bool {
        match self {
            ProgramTarget::Project(root) if !wizc::project::is_virtual_uri(file) => {
                let Some(parent) = Path::new(file).parent() else {
                    return false;
                };
                [root.join("src"), root.join("tests")].iter().any(|dir| {
                    wizc::project::same_file(&parent.to_string_lossy(), &dir.to_string_lossy())
                })
            }
            ProgramTarget::File(entry) => wizc::project::same_file(&entry.to_string_lossy(), file),
            ProgramTarget::Virtual(open) => wizc::project::same_file(open, file),
            ProgramTarget::Project(_) => false,
        }
    }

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

fn virtual_session(
    request: &CompilerRequest,
    file: &str,
    source: String,
) -> Result<Session, CompilerError> {
    let name = if wizc::project::is_virtual_uri(file) {
        "buffer".to_string()
    } else {
        Path::new(file)
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| "buffer".to_string())
    };
    let db = wizc::RootDatabase::default();
    let modules = vec![wizc::project::analyze_source_with_request(
        request, &db, &name, file, source,
    )?];
    Session::from_modules_with_request(request, modules, 0)
}

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}

fn validate_query(
    method: &str,
    params: &Value,
    transport_params: &[&str],
) -> Result<QueryKind, QueryError> {
    let Some(query) = QUERIES.iter().find(|query| query.name == method) else {
        return if method.is_empty() {
            Err("a request needs a `method`".into())
        } else {
            Err(format!("no query `{method}`").into())
        };
    };
    let object = params
        .as_object()
        .ok_or_else(|| format!("`{method}` parameters must be an object"))?;
    if let Some(name) = object.keys().find(|name| {
        !query.params.iter().any(|param| param.name == name.as_str())
            && !transport_params.contains(&name.as_str())
    }) {
        return Err(format!("`{method}` has no `{name}` parameter").into());
    }
    if let Some(param) = query
        .params
        .iter()
        .find(|param| param.rule == ParamRule::Required && !object.contains_key(param.name))
    {
        return Err(format!("`{method}` needs `{}`", param.name).into());
    }
    for param in query.params {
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
            return Err(format!("`{method}` parameter `{}` must be {expected}", param.name).into());
        }
    }
    for (index, param) in query.params.iter().enumerate() {
        let ParamRule::ExactlyOne(group) = param.rule else {
            continue;
        };
        if query.params[..index]
            .iter()
            .any(|earlier| earlier.rule == ParamRule::ExactlyOne(group))
        {
            continue;
        }
        let members: Vec<_> = query
            .params
            .iter()
            .filter(|member| member.rule == ParamRule::ExactlyOne(group))
            .map(|member| member.name)
            .collect();
        let supplied = members
            .iter()
            .filter(|name| object.contains_key(**name))
            .count();
        if supplied != 1 {
            let names = members
                .iter()
                .map(|name| format!("`{name}`"))
                .collect::<Vec<_>>()
                .join(" or ");
            return Err(format!("{method} needs exactly one of {names}").into());
        }
    }
    Ok(query.kind)
}

fn value_text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("`{name}` must be a string"))
}

fn number(value: &Value, name: &str) -> Result<u32, String> {
    // Truncating to `u32` would answer for a *different* position, which is
    // worse than refusing.
    value
        .as_u64()
        .and_then(|n| u32::try_from(n).ok())
        .ok_or_else(|| format!("`{name}` must be a number that fits a file"))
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
            );
        }
        request.try_publish().unwrap();
    }

    #[test]
    fn read_composition_leaves_one_publication_to_its_caller() {
        let service = Service::new();
        let request = CompilerRequest::new(CompilerProfile::default());
        assert!(matches!(
            service.read_with_request(&request, "open", &json!({ "file": "unused.wzi" }), &[]),
            Err(QueryError::Request(_))
        ));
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
        service
            .open_buffer("untitled:limited", "fn main() {}".to_string())
            .unwrap();
        assert_eq!(service.programs.len(), 1);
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
        let error = match target.load_confined(
            &CompilerRequest::new(CompilerProfile::default()),
            &[],
            None,
        ) {
            Ok(_) => panic!("a virtual document exists only while its buffer does"),
            Err(error) => error,
        };
        assert_eq!(error.code(), "missing-buffer");
    }

    #[test]
    fn a_shared_buffer_updates_every_program_that_imports_it() {
        let root = scratch("shared");
        let shared = root.join("shared.wzi");
        let first = root.join("first.wzi");
        let second = root.join("second.wzi");
        write(&shared, "pub fn value() -> Int { 1 }\n");
        let entry = "import shared as shared\n\nfn main() -> Int { shared.value() }\n";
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
            service
                .sessions()
                .all(|session| { session.source(&shared.to_string_lossy()) == Some(edited) })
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
                    "source": "import extra as extra\n\nfn main() { let _ = extra.value() }\n",
                }),
            )
            .expect("entry edit");

        let session = service
            .session_of(&main.to_string_lossy())
            .expect("entry session");
        assert!(session.index_of(&extra.to_string_lossy()).is_some());
        assert!(
            session.diagnostics().is_empty(),
            "{:?}",
            session.diagnostics()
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
        let entry = "import shared as shared\n\nfn main() -> Int { shared.value() }\n";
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
            service
                .sessions()
                .all(|session| { session.source(&shared.to_string_lossy()) == Some(saved) })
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
            "import numbers as numbers\n\nfn main() { let _ = numbers.value() }\n",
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
            remaining.source(&imported.to_string_lossy()),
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
        let before = "import helper as helper\n\nfn main() { let _ = helper.value() }\n";
        let after = "import helper as helper\n\nfn main() { let _ = helper.value() + 1 }\n";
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
                .and_then(|session| session.source(&main.to_string_lossy())),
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

        let mut service = Service::confined(&confinement).expect("confined service");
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

        let mut service = Service::confined(&root).expect("confined service");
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
                .and_then(|session| session.source(&root.join("main.wzi").to_string_lossy())),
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

        let mut service = Service::confined(&root).expect("confined service");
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
        let revision = before.revision(&entry.to_string_lossy());
        let counts = before.query_counts();
        let files = before.files();
        let diagnostics = serde_json::to_value(before.diagnostics()).expect("diagnostics");
        let rename = before
            .rename(&entry.to_string_lossy(), 3, "start")
            .expect_err("loose programs do not promise project rename");

        let error = service
            .call(
                "edit",
                &json!({
                    "file": entry.to_string_lossy(),
                    "source": "import extra as extra\n\nfn main() { let _ = extra.value() }\n",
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
        assert_eq!(after.source(&entry.to_string_lossy()), Some(original));
        assert_eq!(after.revision(&entry.to_string_lossy()), revision);
        assert_eq!(after.query_counts(), counts);
        assert_eq!(after.files(), files);
        assert_eq!(
            serde_json::to_value(after.diagnostics()).expect("diagnostics"),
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
