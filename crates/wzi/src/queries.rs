//! One dispatch table, shared by every frontend.
//!
//! The CLI, the JSON-RPC service, the LSP server and the MCP server are four
//! thin clients of the same queries ([docs/design/compiler-architecture.md]).
//! Making them literally share this table is what stops them drifting: a query
//! added here is available to all four, and none of them can answer a question
//! the others cannot.

use std::path::Path;

use serde_json::{Value, json};
use wizc::api::Session;

/// A workspace: one session per program the client has opened. An editor has
/// several files open at once, and opening the second must not blind the
/// server to the first.
pub struct Service {
    sessions: Vec<Session>,
    /// The one most recently opened or edited, for queries with no file.
    current: Option<usize>,
}

/// One query the service answers, with the shape of its parameters.
pub struct Query {
    pub name: &'static str,
    pub summary: &'static str,
    /// Parameter name, whether it is required, and what it means.
    pub params: &'static [(&'static str, bool, &'static str)],
}

pub const QUERIES: &[Query] = &[
    Query {
        name: "open",
        summary: "Open an entry file and everything it imports, or a project directory.",
        params: &[
            ("file", false, "path to an entry .wzi file"),
            ("root", false, "path to a project directory instead"),
        ],
    },
    Query {
        name: "edit",
        summary: "Replace one file's text and re-check the program.",
        params: &[
            ("file", true, "path of the open file"),
            ("source", true, "its new full text"),
        ],
    },
    Query {
        name: "diagnostics",
        summary: "Every diagnostic in the program, with machine-applicable fixes.",
        params: &[],
    },
    Query {
        name: "typeAt",
        summary: "The type of the expression at a position.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "expectedType",
        summary: "The type a value written at this position has to have, including \
                  between tokens, where nothing is written yet.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "allowedEffects",
        summary: "What a function may do here: the enclosing `uses` clause.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "symbols",
        summary: "Everything nameable at a position, with types.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "members",
        summary: "What can follow a `.` here: the receiver's fields, then every \
                  function in scope whose first parameter it fits.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "hover",
        summary: "What the compiler knows about the thing at a position.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "definition",
        summary: "Where the name at a position was written.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "rename",
        summary: "A revision-stamped semantic workspace rename, including file renames.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
            ("new_name", true, "the canonical replacement name"),
        ],
    },
    Query {
        name: "holes",
        summary: "Every `???` in the program: the type that belongs there, what a \
                  function here may do, what is in scope, and ranked ways to fill it.",
        params: &[],
    },
    Query {
        name: "fits",
        summary: "The same, for the position under a cursor — whether or not a `???` \
                  is written there. A cursor is a hole.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "contextFor",
        summary: "Everything that bears on the gap at a position: the type that belongs                   there, what is in scope, what would fit, and the declarations a reader                   needs — the expected type's own, and every candidate's.",
        params: &[
            ("file", true, "path"),
            ("line", true, "zero-based line"),
            ("column", true, "zero-based column"),
        ],
    },
    Query {
        name: "effects",
        summary: "What every function in the program can do.",
        params: &[],
    },
    Query {
        name: "format",
        summary: "One file in canonical style.",
        params: &[("file", true, "path")],
    },
    Query {
        name: "explain",
        summary: "The long-form explanation of a diagnostic code.",
        params: &[("code", true, "a diagnostic code, such as missing-effect")],
    },
    Query {
        name: "explained",
        summary: "Every diagnostic code that has a long-form explanation.",
        params: &[],
    },
    Query {
        name: "sarif",
        summary: "The diagnostics as SARIF 2.1.0, for code scanning and CI interop.",
        params: &[],
    },
];

impl Service {
    pub fn new() -> Service {
        Service {
            sessions: Vec::new(),
            current: None,
        }
    }

    /// The session that knows a file, if any.
    pub fn session_of(&self, file: &str) -> Option<&Session> {
        self.sessions
            .iter()
            .find(|session| session.index_of(file).is_some())
    }

    /// Every open program, so a whole-workspace answer misses nothing.
    pub fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    /// Opens a program from source the client is holding, which may never have
    /// been written to disk.
    pub fn open_buffer(&mut self, file: &str, source: String) {
        if let Some(index) = self.find(file) {
            self.sessions[index].edit(file, source);
            self.current = Some(index);
            return;
        }
        let session = match Session::open(Path::new(file)) {
            Ok(mut session) => {
                session.edit(file, source);
                session
            }
            // No file on disk: an untitled buffer is still a program.
            Err(_) => {
                let name = Path::new(file)
                    .file_stem()
                    .map(|stem| stem.to_string_lossy().into_owned())
                    .unwrap_or_else(|| "buffer".to_string());
                let modules = vec![wizc::project::analyze_source(&name, file, source)];
                Session::from_modules(modules, 0)
            }
        };
        self.sessions.push(session);
        self.current = Some(self.sessions.len() - 1);
    }

    /// Forgets a document the client closed.
    ///
    /// Only the program it *anchors* goes with it: closing a module someone
    /// peeked at must not take the file that imports it, which is still open
    /// in front of the user.
    pub fn close(&mut self, file: &str) {
        let Some(index) = self.find(file) else {
            return;
        };
        let session = &self.sessions[index];
        let entry = session
            .modules
            .get(session.entry)
            .map(|module| module.path.clone())
            .unwrap_or_default();
        if !same_file(&entry, file) {
            return;
        }
        self.sessions.remove(index);
        self.current = None;
    }

    fn find(&self, file: &str) -> Option<usize> {
        self.sessions
            .iter()
            .position(|session| session.index_of(file).is_some())
    }

    /// Runs one query. `Err` is a message for the client, never a panic: a
    /// service that dies on a malformed request is a service an editor cannot
    /// keep open.
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "open" => {
                // Opening a file that is already covered is a no-op, not a
                // second copy that `edit` will never reach.
                if let Some(file) = params.get("file").and_then(Value::as_str)
                    && let Some(index) = self.find(file)
                {
                    self.current = Some(index);
                    return Ok(json!({ "files": self.sessions[index].files() }));
                }
                let session = match (params.get("file"), params.get("root")) {
                    (Some(file), _) => {
                        Session::open(Path::new(text(file, "file")?)).map_err(|e| e.message)?
                    }
                    (None, Some(root)) => Session::open_project(Path::new(text(root, "root")?))
                        .map_err(|e| e.message)?,
                    (None, None) => return Err("open needs `file` or `root`".to_string()),
                };
                let files = session.files();
                self.sessions.push(session);
                self.current = Some(self.sessions.len() - 1);
                Ok(json!({ "files": files }))
            }
            "edit" => {
                let file = text(params.get("file").ok_or("edit needs `file`")?, "file")?;
                let source = text(params.get("source").ok_or("edit needs `source`")?, "source")?;
                let index = self
                    .find(file)
                    .ok_or_else(|| format!("`{file}` is not open"))?;
                self.sessions[index].edit(file, source.to_string());
                self.current = Some(index);
                Ok(json!({ "ok": true }))
            }
            "diagnostics" => {
                self.any_open()?;
                let mut all = Vec::new();
                for session in &self.sessions {
                    all.extend(session.diagnostics());
                }
                Ok(json!(all))
            }
            "typeAt" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!({ "type": session.type_at(&file, offset) }))
            }
            "expectedType" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!({ "expected_type": session.expected_type(&file, offset) }))
            }
            "allowedEffects" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!({ "allowed_effects": session.allowed_effects(&file, offset) }))
            }
            "symbols" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.symbols(&file, offset)))
            }
            "members" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.members(&file, offset)))
            }
            "hover" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.hover(&file, offset)))
            }
            "definition" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.definition(&file, offset)))
            }
            "rename" => {
                let (file, offset) = self.position(params)?;
                let new_name = text(
                    params.get("new_name").ok_or("rename needs `new_name`")?,
                    "new_name",
                )?;
                let session = self.for_file(&file)?;
                session
                    .rename(&file, offset, new_name)
                    .map(|change| json!(change))
                    .map_err(|failure| format!("{}: {}", failure.code, failure.message))
            }
            "holes" => {
                self.any_open()?;
                let mut all = Vec::new();
                for session in &self.sessions {
                    all.extend(session.holes());
                }
                Ok(json!(all))
            }
            "fits" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.fits(&file, offset)))
            }
            "contextFor" => {
                let (file, offset) = self.position(params)?;
                let session = self.for_file(&file)?;
                Ok(json!(session.context_for(&file, offset)))
            }
            "effects" => {
                self.any_open()?;
                let mut all = Vec::new();
                for session in &self.sessions {
                    all.extend(session.effects());
                }
                Ok(json!(all))
            }
            "format" => {
                let file = text(params.get("file").ok_or("format needs `file`")?, "file")?;
                let session = self.for_file(file)?;
                match session.format(file) {
                    Some(Ok(text)) => Ok(json!({ "text": text })),
                    Some(Err(diagnostics)) => Ok(json!({ "diagnostics": diagnostics })),
                    None => Err(format!("`{file}` is not open")),
                }
            }
            "explain" => {
                let code = text(params.get("code").ok_or("explain needs `code`")?, "code")?;
                Ok(json!({
                    "code": code,
                    "explanation": wizc::explain::explain(code),
                }))
            }
            "explained" => Ok(json!(wizc::explain::explained())),
            "sarif" => {
                self.any_open()?;
                let mut found = Vec::new();
                let mut sources = Vec::new();
                for session in &self.sessions {
                    found.extend(session.diagnostics());
                    for module in &session.modules {
                        sources.push((module.path.clone(), module.source.clone()));
                    }
                }
                Ok(wizc::api::sarif(&found, &sources))
            }
            "" => Err("a request needs a `method`".to_string()),
            other => Err(format!("no query `{other}`")),
        }
    }

    fn any_open(&self) -> Result<(), String> {
        if self.sessions.is_empty() {
            return Err("no program is open — call `open` first".to_string());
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
        let file = text(params.get("file").ok_or("this query needs `file`")?, "file")?.to_string();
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

impl Default for Service {
    fn default() -> Self {
        Service::new()
    }
}

/// Paths reach us from editors in whatever shape the client uses, so compare
/// them the way a filesystem would rather than byte for byte.
fn same_file(a: &str, b: &str) -> bool {
    let norm = |s: &str| s.replace('\\', "/").trim_start_matches("./").to_lowercase();
    norm(a) == norm(b)
}

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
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
