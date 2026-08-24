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

pub struct Service {
    session: Option<Session>,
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
        summary: "The type a value written at this position has to have.",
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
        name: "holes",
        summary: "Every `???` in the program: the type that belongs there, what a \
                  function here may do, what is in scope, and ranked ways to fill it.",
        params: &[],
    },
    Query {
        name: "fits",
        summary: "The same, for the one hole at a position.",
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
];

impl Service {
    pub fn new() -> Service {
        Service { session: None }
    }

    pub fn session(&self) -> Option<&Session> {
        self.session.as_ref()
    }

    /// Runs one query. `Err` is a message for the client, never a panic: a
    /// service that dies on a malformed request is a service an editor cannot
    /// keep open.
    pub fn call(&mut self, method: &str, params: &Value) -> Result<Value, String> {
        match method {
            "open" => {
                let session = match (params.get("file"), params.get("root")) {
                    (Some(file), _) => Session::open(Path::new(text(file, "file")?))?,
                    (None, Some(root)) => Session::open_project(Path::new(text(root, "root")?))?,
                    (None, None) => return Err("open needs `file` or `root`".to_string()),
                };
                let files: Vec<&str> = session.modules.iter().map(|m| m.path.as_str()).collect();
                let opened = json!({ "files": files });
                self.session = Some(session);
                Ok(opened)
            }
            "edit" => {
                let file = text(params.get("file").ok_or("edit needs `file`")?, "file")?;
                let source = text(params.get("source").ok_or("edit needs `source`")?, "source")?;
                let session = self.open_session()?;
                if !session.edit(file, source.to_string()) {
                    return Err(format!("`{file}` is not open"));
                }
                Ok(json!({ "ok": true }))
            }
            "diagnostics" => {
                let session = self.open_session()?;
                Ok(json!(session.diagnostics()))
            }
            "typeAt" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!({ "type": session.type_at(&file, offset) }))
            }
            "expectedType" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!({ "expected_type": session.expected_type(&file, offset) }))
            }
            "allowedEffects" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!({ "allowed_effects": session.allowed_effects(&file, offset) }))
            }
            "symbols" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!(session.symbols(&file, offset)))
            }
            "hover" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!(session.hover(&file, offset)))
            }
            "definition" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!(session.definition(&file, offset)))
            }
            "holes" => {
                let session = self.open_session()?;
                Ok(json!(session.holes()))
            }
            "fits" => {
                let (file, offset) = self.position(params)?;
                let session = self.open_session()?;
                Ok(json!(session.fits(&file, offset)))
            }
            "effects" => {
                let session = self.open_session()?;
                Ok(json!(session.effects()))
            }
            "format" => {
                let file = text(params.get("file").ok_or("format needs `file`")?, "file")?;
                let session = self.open_session()?;
                match session.format(file) {
                    Ok(text) => Ok(json!({ "text": text })),
                    Err(diagnostics) => Ok(json!({ "diagnostics": diagnostics })),
                }
            }
            "explain" => {
                let code = text(params.get("code").ok_or("explain needs `code`")?, "code")?;
                Ok(json!({
                    "code": code,
                    "explanation": wizc::explain::explain(code),
                }))
            }
            other => Err(format!("no query `{other}`")),
        }
    }

    fn open_session(&mut self) -> Result<&mut Session, String> {
        self.session
            .as_mut()
            .ok_or_else(|| "no program is open — call `open` first".to_string())
    }

    /// A file and an offset from an editor's line and column.
    fn position(&mut self, params: &Value) -> Result<(String, u32), String> {
        let file = text(params.get("file").ok_or("this query needs `file`")?, "file")?.to_string();
        let line = number(params.get("line").ok_or("this query needs `line`")?, "line")?;
        let column = number(
            params.get("column").ok_or("this query needs `column`")?,
            "column",
        )?;
        let session = self.open_session()?;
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

fn text<'a>(value: &'a Value, name: &str) -> Result<&'a str, String> {
    value
        .as_str()
        .ok_or_else(|| format!("`{name}` must be a string"))
}

fn number(value: &Value, name: &str) -> Result<u32, String> {
    value
        .as_u64()
        .map(|n| n as u32)
        .ok_or_else(|| format!("`{name}` must be a number"))
}
