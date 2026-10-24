//! `wzi serve`: the query service over stdio.
//!
//! One JSON object per line in, one per line out. No framing to get wrong, no
//! transport to install: a shell pipeline, a test, or an agent can all speak it
//! with `echo`. MCP exposes this catalogue in its protocol envelope; LSP maps
//! its supported editor operations through the same compiler service.

use std::io::{BufRead, Write};

use serde::Serialize;
use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};

use crate::queries::{ParamRule, ParamType, QUERIES, QueryError, Service, prepare_query_error};
use crate::wire::{Line, MAX_MESSAGE_BYTES};

#[cfg(test)]
pub fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, out)
}

pub fn run_with_profile(
    profile: CompilerProfile,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.serve");
    run_with_limits(profile, input, out, MAX_MESSAGE_BYTES)
}

#[cfg(test)]
fn run_with_limit(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    run_with_limits(CompilerProfile::default(), input, out, message_limit)
}

fn run_with_limits(
    profile: CompilerProfile,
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
                respond_error(
                    out,
                    &Value::Null,
                    &format!("bad request: message exceeds the {message_limit}-byte limit"),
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
                respond_error(out, &Value::Null, &format!("bad request: {error}"))?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "shutdown" {
            respond_success(out, &id, json!({ "ok": true }))?;
            return Ok(());
        }
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let operation = CompilerRequest::new(profile);
        let result =
            service.call_prepared_with_request(&operation, method, &params, &[], |result| {
                prepare_response(&operation, &id, result)
            });
        match result {
            Ok(payload) => {
                writeln!(out, "{payload}")?;
                out.flush()?;
            }
            Err(error) => respond_with_request(out, &operation, &id, error)?,
        }
    }
}

fn prepare_response<T: Serialize + ?Sized>(
    request: &CompilerRequest,
    id: &Value,
    result: &T,
) -> Result<String, QueryError> {
    Ok(prepare_json(
        request,
        &SuccessResponse {
            id,
            ok: true,
            result,
        },
    )?)
}

#[derive(Serialize)]
struct SuccessResponse<'a, T: ?Sized> {
    id: &'a Value,
    ok: bool,
    result: &'a T,
}

#[derive(Serialize)]
struct ErrorResponse<'a> {
    id: &'a Value,
    ok: bool,
    error: &'a QueryError,
}

fn prepare_json<T: Serialize + ?Sized>(
    request: &CompilerRequest,
    value: &T,
) -> Result<String, wizc::compiler_control::CompilerError> {
    let mut answer = request.answer()?;
    answer.push_json(value)?;
    answer.finish()
}

fn respond_with_request(
    out: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    let prepared = prepare_query_error(request, error, |error| {
        let payload = prepare_json(
            request,
            &ErrorResponse {
                id,
                ok: false,
                error,
            },
        )?;
        Ok(payload)
    })
    .and_then(|payload| {
        request.try_publish()?;
        Ok(payload)
    });
    match prepared {
        Ok(payload) => {
            writeln!(out, "{payload}")?;
            out.flush()
        }
        Err(refusal) => respond_error(out, id, &refusal),
    }
}

fn respond_success(out: &mut dyn Write, id: &Value, result: Value) -> std::io::Result<()> {
    let payload = json!({ "id": id, "ok": true, "result": result });
    writeln!(out, "{payload}")?;
    out.flush()
}

fn respond_error<E: Serialize + ?Sized>(
    out: &mut dyn Write,
    id: &Value,
    error: &E,
) -> std::io::Result<()> {
    let payload = json!({ "id": id, "ok": false, "error": error });
    writeln!(out, "{payload}")?;
    out.flush()
}

#[cfg(test)]
pub mod tests {
    use std::cell::Cell;
    use std::io::Cursor;

    use serde::Serialize;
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
            let previous_revision = service.session_of(FILE).unwrap().revision(FILE).unwrap();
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
                |result| super::prepare_response(&request, &json!(7), &result),
            );
            if bytes == RESPONSE.len() {
                assert_eq!(result.unwrap(), RESPONSE);
                assert_eq!(
                    service.session_of(FILE).unwrap().source(FILE).unwrap(),
                    Some(AFTER)
                );
                assert!(!request.cancel_handle().cancel());
            } else {
                let error = CompilerError::BudgetExceeded {
                    accounting_version: 1,
                    limits,
                };
                assert_eq!(result, Err(QueryError::Compiler(error.clone())));
                assert_eq!(request.try_publish(), Err(error));
                assert_eq!(
                    service.session_of(FILE).unwrap().source(FILE).unwrap(),
                    Some(BEFORE)
                );
                assert_eq!(
                    service.session_of(FILE).unwrap().revision(FILE).unwrap(),
                    previous_revision
                );
            }
        }
    }

    #[test]
    fn a_zero_answer_limit_refuses_before_visiting_the_result() {
        use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

        struct Counted<'a>(&'a Cell<u32>);

        impl Serialize for Counted<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                serializer.serialize_str("unadmitted")
            }
        }

        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let visited = Cell::new(0);
        let id = json!(7);
        let result = Counted(&visited);
        let refused = super::prepare_json(
            &request,
            &super::SuccessResponse {
                id: &id,
                ok: true,
                result: &result,
            },
        );
        let error = refused.expect_err("a zero-byte answer limit must refuse the response");
        assert_eq!(
            error,
            CompilerError::BudgetExceeded {
                accounting_version: 1,
                limits,
            }
        );
        assert_eq!(visited.get(), 0);
        assert_eq!(request.try_publish(), Err(error));
    }

    #[test]
    fn a_zero_answer_limit_refuses_a_borrowed_sarif_response() {
        use crate::queries::{QueryAnswer, QueryError, Service};
        use wizc::compiler_control::{CompilerError, CompilerLimits, CompilerRequest};

        const FILE: &str = "untitled:sarif-budget.wzi";
        let mut service = Service::new();
        service
            .open_buffer(FILE, "fn main() { missing }\n".into())
            .unwrap();
        let limits = CompilerLimits {
            answer_bytes: 0,
            ..CompilerLimits::default()
        };
        let request = CompilerRequest::new(limits.validate().unwrap());
        let received_sarif = Cell::new(false);
        let result =
            service.call_prepared_with_request(&request, "sarif", &json!({}), &[], |answer| {
                received_sarif.set(matches!(answer, QueryAnswer::Sarif(_)));
                super::prepare_response(&request, &json!(7), answer)
            });
        let error = CompilerError::BudgetExceeded {
            accounting_version: 1,
            limits,
        };
        assert!(received_sarif.get(), "SARIF stayed a serializable report");
        assert_eq!(result, Err(QueryError::Compiler(error.clone())));
        assert_eq!(request.try_publish(), Err(error));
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

    pub const CALLABLE_TARGETS: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_targets.wzi"
    );

    pub fn callable_cases() -> Vec<(String, bool, bool)> {
        callable_cases_for(CALLABLE_TARGETS)
    }

    pub fn callable_cases_for(base: &str) -> Vec<(String, bool, bool)> {
        let unchanged = base.replacen("    1", "    2", 1);
        let growth = base.replacen("    1", "    print(\"answering\")\n    1", 1);
        let ceiling = base
            .replacen("pub fn answer()", "pub effect audit\n\npub fn answer()", 1)
            .replacen("uses io", "uses audit, io", 1);
        vec![
            (base.to_string(), false, false),
            (unchanged, false, false),
            (growth, true, false),
            (base.to_string(), false, false),
            (ceiling, false, true),
        ]
    }

    pub fn callable_position(source: &str, needle: &str) -> (u32, u32) {
        let at = source.rfind(needle).expect("query marker");
        let head = &source[..at];
        (
            head.bytes().filter(|byte| *byte == b'\n').count() as u32,
            head.rsplit('\n').next().unwrap().encode_utf16().count() as u32,
        )
    }

    pub fn assert_callable_facts(facts: &Value, inferred: bool, expanded: bool) {
        assert_eq!(
            facts["inferred"],
            if inferred { json!(["io"]) } else { json!([]) }
        );
        assert_eq!(
            facts["declared"],
            if expanded {
                json!(["audit", "io"])
            } else {
                json!(["io"])
            }
        );
        assert_eq!(
            facts["behavior"],
            if inferred {
                json!(["state"])
            } else {
                json!([])
            }
        );
        assert_eq!(facts["unknown"], json!(false));
        assert_eq!(
            facts["reserved"],
            if expanded {
                json!(["audit", "io"])
            } else if inferred {
                json!([])
            } else {
                json!(["io"])
            }
        );
        assert_eq!(
            facts["origins"],
            if inferred {
                json!([{ "module": "std", "effect": "io", "provenance": "ambient" }])
            } else {
                json!([])
            }
        );
        assert_eq!(facts["forwards"], json!([]));
        assert_eq!(facts["cleanup_forwards"], json!([]));
    }

    #[test]
    fn callable_queries_publish_body_transitions_without_ceiling_drift() {
        let file = scratch("serve-callables.wzi", CALLABLE_TARGETS);
        let mut requests = vec![json!({ "id": 1, "method": "open", "params": { "file": file } })];
        let cases = callable_cases();
        for (index, (source, _, _)) in cases.iter().enumerate() {
            let (line, column) = callable_position(source, "answer()");
            requests.push(json!({ "id": index * 3 + 2, "method": "edit", "params": { "file": file, "source": source } }));
            requests.push(json!({ "id": index * 3 + 3, "method": "hover", "params": { "file": file, "line": line, "column": column } }));
            requests.push(json!({ "id": index * 3 + 4, "method": "symbols", "params": { "file": file, "line": line, "column": column } }));
        }
        requests.push(json!({ "id": 99, "method": "shutdown" }));
        let out = serve(&requests);
        for (index, (_, inferred, expanded)) in cases.iter().enumerate() {
            let hover = &out[index * 3 + 3]["result"];
            assert!(hover.get("effects").is_none());
            assert_callable_facts(&hover["callable"], *inferred, *expanded);
            let symbols = out[index * 3 + 4]["result"].as_array().unwrap();
            let answer = symbols
                .iter()
                .find(|symbol| symbol["name"] == "answer")
                .unwrap();
            assert!(answer.get("effects").is_none());
            assert_eq!(answer["required"], hover["callable"]["declared"]);
            assert_eq!(answer["callable"], hover["callable"]);
        }
    }

    #[test]
    fn callable_context_json_keeps_required_authority_across_edits() {
        let base = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_admission.wzi"
        );
        let file = scratch("serve-callable-context.wzi", base);
        let cases = callable_cases_for(base);
        let mut requests = vec![json!({ "id": 1, "method": "open", "params": { "file": file } })];
        for (index, (source, _, _)) in cases.iter().enumerate() {
            let (line, column) = callable_position(source, "???");
            requests.push(json!({ "id": index * 2 + 2, "method": "edit", "params": { "file": file, "source": source } }));
            requests.push(json!({ "id": index * 2 + 3, "method": "contextFor", "params": { "file": file, "line": line, "column": column } }));
        }
        requests.push(json!({ "id": 99, "method": "shutdown" }));
        let out = serve(&requests);
        for (index, (_, inferred, expanded)) in cases.iter().enumerate() {
            let result = &out[index * 2 + 3]["result"];
            let hole = result;
            let answer = hole["in_scope"]
                .as_array()
                .unwrap()
                .iter()
                .find(|symbol| symbol["name"] == "answer")
                .unwrap();
            assert_callable_facts(&answer["callable"], *inferred, *expanded);
            assert_eq!(answer["required"], answer["callable"]["declared"]);
            let fit = hole["fits"]
                .as_array()
                .unwrap()
                .iter()
                .find(|fit| fit["text"] == "answer()");
            assert_eq!(fit.is_some(), !expanded);
            if let Some(fit) = fit {
                assert_eq!(fit["required"], json!(["io"]));
                assert_eq!(fit["callable"], answer["callable"]);
            }
        }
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
                .any(|r| r["function"] == json!("main") && r["inferred"] == json!(["io"]))
        );
        assert!(out[9]["result"]["explanation"].is_string());
    }

    #[test]
    fn authority_transition_discards_the_candidate_and_rejects_stale_revisions() {
        let before = "pub fn answer() -> Int { 1 }\n";
        let after = "pub fn answer() -> Int { 2 }\n";
        let file = scratch("authority_transition.wzi", before);
        let params = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":0,"beforeColumn":7,"afterLine":0,"afterColumn":7});
        let mut stale = params.clone();
        stale["expectedRevision"] = json!(1);
        let out = serve(&[
            json!({"id":1,"method":"open","params":{"file":file}}),
            json!({"id":2,"method":"authorityTransition","params":params}),
            json!({"id":3,"method":"authorityTransition","params":stale}),
            json!({"id":4,"method":"effects"}),
            json!({"id":5,"method":"shutdown"}),
        ]);
        assert_eq!(
            out[2]["result"]["overall"],
            json!("noChange"),
            "{}",
            out[2]["result"]
        );
        assert_eq!(out[2]["result"]["source_pair"]["replacement"], json!(after));
        assert_eq!(out[3]["error"]["code"], json!("compiler-invalidated"));
        assert!(
            out[4]["result"]
                .as_array()
                .unwrap()
                .iter()
                .any(|row| row["function"] == "answer" && row["inferred"] == json!([]))
        );
        assert_eq!(std::fs::read_to_string(file).unwrap(), before);
    }

    #[test]
    fn authority_transition_distinguishes_growth_decrease_and_widening() {
        const BEFORE: &str = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi"
        );
        const GROWTH: &str = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi"
        );
        const CEILING: &str = include_str!(
            "../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi"
        );
        for (name, before, after, expected) in [
            (
                "serve_growth.wzi",
                BEFORE,
                GROWTH,
                ["audit", "compatible", "increased", "unchanged"],
            ),
            (
                "serve_decrease.wzi",
                GROWTH,
                BEFORE,
                ["changed", "compatible", "decreased", "unchanged"],
            ),
            (
                "serve_widening.wzi",
                BEFORE,
                CEILING,
                ["changed", "effectBreaking", "unchanged", "widened"],
            ),
        ] {
            let file = scratch(name, before);
            let params = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":2,"beforeColumn":7,"afterLine":2,"afterColumn":7});
            let out = serve(&[
                json!({"id":1,"method":"open","params":{"file":file}}),
                json!({"id":2,"method":"authorityTransition","params":params}),
                json!({"id":3,"method":"shutdown"}),
            ]);
            let transition = &out[2]["result"];
            assert_eq!(transition["assessed"], true, "{transition}");
            assert_eq!(
                [
                    &transition["overall"],
                    &transition["public_compatibility"],
                    &transition["exercise"]["change"],
                    &transition["ceiling"]["change"],
                ]
                .map(Value::clone),
                expected.map(|value| json!(value)),
                "{name}"
            );
            assert_eq!(std::fs::read_to_string(file).unwrap(), before);
        }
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
