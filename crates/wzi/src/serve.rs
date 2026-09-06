//! `wzi serve` — the query service over stdio.
//!
//! One JSON object per line in, one per line out. No framing to get wrong, no
//! transport to install: a shell pipeline, a test, or an agent can all speak it
//! with `echo`. MCP exposes this catalogue in its protocol envelope; LSP maps
//! its supported editor operations through the same compiler service.

use std::io::{BufRead, Write};

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};

use crate::queries::{ParamRule, ParamType, QUERIES, QueryError, Service};
use crate::wire::{Line, MAX_MESSAGE_BYTES};

pub fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.serve");
    run_with_limit(input, out, MAX_MESSAGE_BYTES)
}

fn run_with_limit(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    let mut service = Service::new();
    let banner = json!({
        "service": "wzi",
        "version": env!("CARGO_PKG_VERSION"),
        "queries": QUERIES
            .iter()
            .map(|q| json!({
                "name": q.name,
                "summary": q.summary,
                "params": q.params
                    .iter()
                    .map(|param| {
                        let kind = match param.kind {
                            ParamType::String => "string",
                            ParamType::Position => "non-negative integer",
                        };
                        let exactly_one = match param.rule {
                            ParamRule::Required => None,
                            ParamRule::ExactlyOne(group) => Some(group),
                        };
                        json!({
                            "name": param.name,
                            "type": kind,
                            "required": param.rule == ParamRule::Required,
                            "exactlyOneGroup": exactly_one,
                            "about": param.about,
                        })
                    })
                    .collect::<Vec<_>>(),
            }))
            .collect::<Vec<_>>(),
    });
    writeln!(out, "{banner}")?;
    out.flush()?;

    loop {
        let line = match crate::wire::read_line_with_limit(input, message_limit)? {
            Line::Bytes(line) => line,
            Line::Eof => return Ok(()),
            Line::TooLong => {
                respond(
                    out,
                    &Value::Null,
                    Err(
                        format!("bad request: message exceeds the {message_limit}-byte limit")
                            .into(),
                    ),
                )?;
                continue;
            }
        };
        if line.iter().all(u8::is_ascii_whitespace) {
            continue;
        }
        let request: Value = match serde_json::from_slice(&line) {
            Ok(value) => value,
            Err(error) => {
                respond(
                    out,
                    &Value::Null,
                    Err(format!("bad request: {error}").into()),
                )?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "shutdown" {
            respond(out, &id, Ok(json!({ "ok": true })))?;
            return Ok(());
        }
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let operation = CompilerRequest::new(CompilerProfile::default());
        let result =
            service.call_prepared_with_request(&operation, method, &params, &[], |result| {
                prepare_response(&operation, &id, result)
            });
        match result {
            Ok(payload) => {
                writeln!(out, "{payload}")?;
                out.flush()?;
            }
            Err(error) => respond(out, &id, Err(error))?,
        }
    }
}

fn prepare_response(
    request: &CompilerRequest,
    id: &Value,
    result: Value,
) -> Result<String, QueryError> {
    Ok(request.prepare_json(&json!({ "id": id, "ok": true, "result": result }))?)
}

fn respond(
    out: &mut dyn Write,
    id: &Value,
    result: Result<Value, QueryError>,
) -> std::io::Result<()> {
    let payload = match result {
        Ok(result) => json!({ "id": id, "ok": true, "result": result }),
        Err(error) => json!({ "id": id, "ok": false, "error": error }),
    };
    writeln!(out, "{payload}")?;
    out.flush()
}

#[cfg(test)]
pub mod tests {
    use std::io::Cursor;

    use serde_json::{Value, json};

    #[test]
    fn the_complete_response_is_admitted_before_an_edit_publishes() {
        use crate::queries::{QueryError, Service};
        use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

        const FILE: &str = "untitled:budget.wzi";
        const BEFORE: &str = "fn value() -> Int { 1 }\n";
        const AFTER: &str = "fn value() -> Int { 2 }\n";
        const RESPONSE: &str = r#"{"id":7,"ok":true,"result":{"ok":true}}"#;
        for bytes in [RESPONSE.len(), RESPONSE.len() - 1] {
            let mut service = Service::new();
            service.open_buffer(FILE, BEFORE.into()).unwrap();
            let previous_revision = service.session_of(FILE).unwrap().revision(FILE);
            let limits = CompilerLimits {
                answer_bytes: bytes as u64,
                ..CompilerLimits::default()
            };
            let request = CompilerRequest::new(limits.validate().unwrap());
            let result = service.call_prepared_with_request(
                &request,
                "edit",
                &json!({"file": FILE, "source": AFTER}),
                &[],
                |result| super::prepare_response(&request, &json!(7), result),
            );
            if bytes == RESPONSE.len() {
                assert_eq!(result.unwrap(), RESPONSE);
                assert_eq!(service.session_of(FILE).unwrap().source(FILE), Some(AFTER));
                assert!(!request.cancel_handle().cancel());
            } else {
                let error = CompilerError::BudgetExceeded {
                    accounting_version: 1,
                    limits,
                };
                assert_eq!(result, Err(QueryError::Compiler(error.clone())));
                assert_eq!(request.try_publish(), Err(error));
                assert_eq!(service.session_of(FILE).unwrap().source(FILE), Some(BEFORE));
                assert_eq!(
                    service.session_of(FILE).unwrap().revision(FILE),
                    previous_revision
                );
            }
        }
    }

    /// Writes a program to a scratch file and returns its path, so the
    /// frontends can be driven exactly as an editor would drive them.
    pub fn scratch(name: &str, source: &str) -> String {
        let dir = std::env::temp_dir().join(format!("wzi-frontend-tests-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("scratch directory");
        let path = dir.join(name);
        std::fs::write(&path, source).expect("scratch file");
        path.to_string_lossy().replace('\\', "/")
    }

    pub const PROGRAM: &str = "fn double(n: Int) -> Int {\n    n * 2\n}\n\nfn main() uses io {\n    let total = double(21)\n    print(\"{total}\")\n}\n";

    /// Runs the line-based service over a script of requests.
    fn serve(requests: &[Value]) -> Vec<Value> {
        let mut input = String::new();
        for request in requests {
            input.push_str(&request.to_string());
            input.push('\n');
        }
        let mut out = Vec::new();
        super::run(&mut Cursor::new(input.into_bytes()), &mut out).expect("the service runs");
        String::from_utf8(out)
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("one object per line"))
            .collect()
    }

    #[test]
    fn the_banner_lists_every_query() {
        let out = serve(&[json!({ "id": 1, "method": "shutdown" })]);
        let names: Vec<&str> = out[0]["queries"]
            .as_array()
            .expect("queries")
            .iter()
            .map(|q| q["name"].as_str().expect("a name"))
            .collect();
        assert!(names.contains(&"diagnostics"), "{names:?}");
        assert!(names.contains(&"allowedEffects"), "{names:?}");
        assert_eq!(names.len(), crate::queries::QUERIES.len());
    }

    #[test]
    fn a_query_before_open_says_so_instead_of_dying() {
        let out = serve(&[
            json!({ "id": 1, "method": "diagnostics" }),
            json!({ "id": 2, "method": "shutdown" }),
        ]);
        assert_eq!(out[1]["ok"], json!(false));
        assert!(
            out[1]["error"]
                .as_str()
                .expect("a message")
                .contains("open"),
            "{}",
            out[1]
        );
    }

    #[test]
    fn a_malformed_request_does_not_end_the_session() {
        let mut input = String::from("not json\n");
        input.push_str(&json!({ "id": 2, "method": "shutdown" }).to_string());
        input.push('\n');
        let mut out = Vec::new();
        super::run(&mut Cursor::new(input.into_bytes()), &mut out).expect("the service runs");
        let lines: Vec<&str> = std::str::from_utf8(&out).expect("utf-8").lines().collect();
        assert_eq!(lines.len(), 3, "banner, error, shutdown");
        assert!(lines[1].contains("bad request"), "{}", lines[1]);
    }

    #[test]
    fn an_oversized_request_is_drained_before_the_next_line() {
        let mut input = Cursor::new(b"12345\n{}\n".to_vec());
        let mut out = Vec::new();
        super::run_with_limit(&mut input, &mut out, 4).expect("the service runs");
        let lines: Vec<Value> = std::str::from_utf8(&out)
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("JSON response"))
            .collect();
        assert_eq!(lines.len(), 3, "banner and two answers");
        assert!(lines[1]["error"].as_str().unwrap().contains("4-byte limit"));
        assert_eq!(lines[2]["ok"], json!(false));
    }

    #[test]
    fn every_position_query_answers_from_the_checker() {
        let file = scratch("serve.wzi", PROGRAM);
        let out = serve(&[
            json!({ "id": 1, "method": "open", "params": { "file": file } }),
            json!({ "id": 2, "method": "diagnostics" }),
            // `total` in `let total = double(21)`
            json!({ "id": 3, "method": "typeAt", "params": { "file": file, "line": 5, "column": 9 } }),
            // the `double` being called
            json!({ "id": 4, "method": "hover", "params": { "file": file, "line": 5, "column": 17 } }),
            json!({ "id": 5, "method": "definition", "params": { "file": file, "line": 5, "column": 17 } }),
            json!({ "id": 6, "method": "allowedEffects", "params": { "file": file, "line": 6, "column": 10 } }),
            json!({ "id": 7, "method": "symbols", "params": { "file": file, "line": 6, "column": 10 } }),
            json!({ "id": 8, "method": "effects" }),
            json!({ "id": 9, "method": "explain", "params": { "code": "missing-effect" } }),
            json!({ "id": 10, "method": "shutdown" }),
        ]);
        assert_eq!(out[2]["result"], json!([]), "the program is clean");
        assert_eq!(out[3]["result"]["type"], json!("Int"));
        assert_eq!(out[4]["result"]["what"], json!("fn double"));
        assert_eq!(out[4]["result"]["ty"], json!("fn(Int) -> Int"));
        assert_eq!(out[5]["result"]["start"]["line"], json!(0));
        assert_eq!(out[6]["result"]["allowed_effects"], json!(["io"]));
        let names: Vec<&str> = out[7]["result"]
            .as_array()
            .expect("symbols")
            .iter()
            .map(|s| s["name"].as_str().expect("a name"))
            .collect();
        assert!(names.contains(&"total"), "the local is in scope");
        assert!(names.contains(&"double"), "so is the function");
        assert!(!names.contains(&"n"), "another function's parameter is not");
        let rows = out[8]["result"].as_array().expect("effects");
        assert!(
            rows.iter()
                .any(|r| r["function"] == json!("main") && r["effects"] == json!(["io"]))
        );
        assert!(out[9]["result"]["explanation"].is_string());
    }

    #[test]
    fn an_edit_is_re_checked() {
        let file = scratch("edit.wzi", PROGRAM);
        let broken = "fn main() {\n    print(\"hi\")\n}\n";
        let out = serve(&[
            json!({ "id": 1, "method": "open", "params": { "file": file } }),
            json!({ "id": 2, "method": "edit", "params": { "file": file, "source": broken } }),
            json!({ "id": 3, "method": "diagnostics" }),
            json!({ "id": 4, "method": "shutdown" }),
        ]);
        let found = out[3]["result"].as_array().expect("diagnostics");
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0]["code"], json!("missing-effect"));
        assert!(!found[0]["fixits"].as_array().expect("fixits").is_empty());
    }
}
