use super::*;

use std::cell::Cell;
use std::io::Cursor;

use serde_json::{Value, json};

use super::test_support::{
    CALLABLE_TARGETS, PROGRAM, assert_callable_facts, callable_cases, callable_cases_for,
    callable_position, scratch,
};

fn run(input: &mut dyn BufRead, replies: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, replies)
}

fn run_with_limit(
    input: &mut dyn BufRead,
    replies: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    run_with_limits(CompilerProfile::default(), input, replies, message_limit)
}

fn serve(requests: &[Value]) -> Vec<Value> {
    let mut input = String::new();
    for request in requests {
        input.push_str(&request.to_string());
        input.push('\n');
    }
    let mut output = Vec::new();
    run(&mut Cursor::new(input.into_bytes()), &mut output).expect("the service runs");
    String::from_utf8(output)
        .expect("utf-8")
        .lines()
        .map(|line| serde_json::from_str(line).expect("one object per line"))
        .collect()
}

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
        service.open_buffer(FILE, BEFORE).unwrap();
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
            |result| prepare_response(&request, &json!(7), &result),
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
                field: wizc::compiler_control::LimitField::AnswerBytes,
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

    struct Counted<'cell>(&'cell Cell<u32>);

    impl serde::Serialize for Counted<'_> {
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
    let refused = prepare_json(
        &request,
        &SuccessResponse {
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
            field: wizc::compiler_control::LimitField::AnswerBytes,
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
        .open_buffer(FILE, "fn main() { missing }\n")
        .unwrap();
    let limits = CompilerLimits {
        answer_bytes: 0,
        ..CompilerLimits::default()
    };
    let request = CompilerRequest::new(limits.validate().unwrap());
    let received_sarif = Cell::new(false);
    let result = service.call_prepared_with_request(&request, "sarif", &json!({}), &[], |answer| {
        received_sarif.set(matches!(answer, QueryAnswer::Sarif(_)));
        prepare_response(&request, &json!(7), answer)
    });
    let error = CompilerError::BudgetExceeded {
        accounting_version: 1,
        limits,
        field: wizc::compiler_control::LimitField::AnswerBytes,
    };
    assert!(received_sarif.get(), "SARIF stayed a serializable report");
    assert_eq!(result, Err(QueryError::Compiler(error.clone())));
    assert_eq!(request.try_publish(), Err(error));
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
    let replies = serve(&requests);
    for (index, (_, inferred, expanded)) in cases.iter().enumerate() {
        let hover = &replies[index * 3 + 3]["result"];
        assert!(hover.get("effects").is_none());
        assert_callable_facts(&hover["callable"], *inferred, *expanded);
        let symbols = replies[index * 3 + 4]["result"].as_array().unwrap();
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
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_callable_admission.wzi"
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
    let replies = serve(&requests);
    for (index, (_, inferred, expanded)) in cases.iter().enumerate() {
        let result = &replies[index * 2 + 3]["result"];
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
    let replies = serve(&[json!({ "id": 1, "method": "shutdown" })]);
    let names: Vec<&str> = replies[0]["queries"]
        .as_array()
        .expect("queries")
        .iter()
        .map(|query| query["name"].as_str().expect("a name"))
        .collect();
    assert!(names.contains(&"diagnostics"), "{names:?}");
    assert!(names.contains(&"allowedEffects"), "{names:?}");
    assert_eq!(names.len(), crate::queries::QUERIES.len());
}

#[test]
fn a_query_before_open_says_so_instead_of_dying() {
    let replies = serve(&[
        json!({ "id": 1, "method": "diagnostics" }),
        json!({ "id": 2, "method": "shutdown" }),
    ]);
    assert_eq!(replies[1]["ok"], json!(false));
    assert!(
        replies[1]["error"]
            .as_str()
            .expect("a message")
            .contains("open"),
        "{}",
        replies[1]
    );
}

#[test]
fn a_malformed_request_does_not_end_the_session() {
    let mut input = String::from("not json\n");
    input.push_str(&json!({ "id": 2, "method": "shutdown" }).to_string());
    input.push('\n');
    let mut output = Vec::new();
    run(&mut Cursor::new(input.into_bytes()), &mut output).expect("the service runs");
    let lines: Vec<&str> = std::str::from_utf8(&output)
        .expect("utf-8")
        .lines()
        .collect();
    assert_eq!(lines.len(), 3, "banner, error, shutdown");
    assert!(lines[1].contains("bad request"), "{}", lines[1]);
}

#[test]
fn an_oversized_request_is_drained_before_the_next_line() {
    let mut input = Cursor::new(b"12345\n{}\n".to_vec());
    let mut output = Vec::new();
    run_with_limit(&mut input, &mut output, 4).expect("the service runs");
    let lines: Vec<Value> = std::str::from_utf8(&output)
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
    let replies = serve(&[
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
    assert_eq!(replies[2]["result"], json!([]), "the program is clean");
    assert_eq!(replies[3]["result"]["type"], json!("Int"));
    assert_eq!(replies[4]["result"]["what"], json!("fn double"));
    assert_eq!(replies[4]["result"]["ty"], json!("fn(Int) -> Int"));
    assert_eq!(replies[5]["result"]["start"]["line"], json!(0));
    assert_eq!(replies[6]["result"]["allowed_effects"], json!(["io"]));
    let names: Vec<&str> = replies[7]["result"]
        .as_array()
        .expect("symbols")
        .iter()
        .map(|symbol| symbol["name"].as_str().expect("a name"))
        .collect();
    assert!(names.contains(&"total"), "the local is in scope");
    assert!(names.contains(&"double"), "so is the function");
    assert!(!names.contains(&"n"), "another function's parameter is not");
    let rows = replies[8]["result"].as_array().expect("effects");
    assert!(
        rows.iter()
            .any(|row| row["function"] == json!("main") && row["inferred"] == json!(["io"]))
    );
    assert!(replies[9]["result"]["explanation"].is_string());
}

#[test]
fn authority_transition_discards_the_candidate_and_rejects_stale_revisions() {
    let before = "pub fn answer() -> Int { 1 }\n";
    let after = "pub fn answer() -> Int { 2 }\n";
    let file = scratch("authority_transition.wzi", before);
    let params = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":0,"beforeColumn":7,"afterLine":0,"afterColumn":7});
    let mut stale = params.clone();
    stale["expectedRevision"] = json!(1);
    let replies = serve(&[
        json!({"id":1,"method":"open","params":{"file":file}}),
        json!({"id":2,"method":"authorityTransition","params":params}),
        json!({"id":3,"method":"authorityTransition","params":stale}),
        json!({"id":4,"method":"effects"}),
        json!({"id":5,"method":"shutdown"}),
    ]);
    assert_eq!(
        replies[2]["result"]["overall"],
        json!("noChange"),
        "{}",
        replies[2]["result"]
    );
    assert_eq!(
        replies[2]["result"]["source_pair"]["replacement"],
        json!(after)
    );
    assert_eq!(replies[3]["error"]["code"], json!("compiler-invalidated"));
    assert!(
        replies[4]["result"]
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
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi"
    );
    const GROWTH: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_growth.wzi"
    );
    const CEILING: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi"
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
            ["changed", "clause-breaking{effect}", "unchanged", "widened"],
        ),
    ] {
        let file = scratch(name, before);
        let params = json!({"file":file,"source":after,"expectedRevision":0,"beforeLine":2,"beforeColumn":7,"afterLine":2,"afterColumn":7});
        let replies = serve(&[
            json!({"id":1,"method":"open","params":{"file":file}}),
            json!({"id":2,"method":"authorityTransition","params":params}),
            json!({"id":3,"method":"shutdown"}),
        ]);
        let transition = &replies[2]["result"];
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
fn a_version_check_accepts_a_sufficient_bump_and_refuses_a_mislabelled_one() {
    const BEFORE: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_before.wzi"
    );
    const CEILING: &str = include_str!(
        "../../../wizc/tests/fixtures/embedded/programs/queries/g053_authority_transition_ceiling.wzi"
    );
    let root = std::env::temp_dir().join(format!("wzi-version-check-{}", std::process::id()));
    let mut paths = Vec::new();
    for (dir, source) in [("base", BEFORE), ("head", CEILING)] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        let path = root.join(dir).join("main.wzi");
        std::fs::write(&path, source).unwrap();
        paths.push(path.to_string_lossy().into_owned());
    }
    let (base, head) = (paths[0].clone(), paths[1].clone());
    let check = |id: u64, proposed: &str| json!({"id":id,"method":"versionCheck","params":{"base":base,"file":head,"previous":"1.2.3","proposed":proposed}});
    let replies = serve(&[
        json!({"id":1,"method":"open","params":{"file":base}}),
        json!({"id":2,"method":"open","params":{"file":head}}),
        check(3, "1.2.4"),
        check(4, "2.0.0"),
        json!({"id":5,"method":"shutdown"}),
    ]);
    let refusal = replies[3]["error"].as_str().unwrap();
    assert!(
        refusal.starts_with("error[mislabelled-version]: 1.2.4 over 1.2.3"),
        "{refusal}"
    );
    assert!(
        refusal.contains("required: a new major version (2.0.0)"),
        "{refusal}"
    );
    assert_eq!(
        replies[4]["result"]["verdict"],
        json!("clause-breaking{effect}")
    );
}

#[test]
fn an_edit_is_re_checked() {
    let file = scratch("edit.wzi", PROGRAM);
    let broken = "fn main() {\n    print(\"hi\")\n}\n";
    let replies = serve(&[
        json!({ "id": 1, "method": "open", "params": { "file": file } }),
        json!({ "id": 2, "method": "edit", "params": { "file": file, "source": broken } }),
        json!({ "id": 3, "method": "diagnostics" }),
        json!({ "id": 4, "method": "shutdown" }),
    ]);
    let found = replies[3]["result"].as_array().expect("diagnostics");
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0]["code"], json!("missing-effect"));
    assert!(!found[0]["fixits"].as_array().expect("fixits").is_empty());
}
