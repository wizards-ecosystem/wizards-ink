//! `wzi serve`: the query service over stdio, one JSON object per line each way.

use std::io::{BufRead, Write};

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};

use crate::queries::{
    ParamKind, ParamRule, QUERIES, Query, QueryError, Service, prepare_json, prepare_query_error,
    publish_when_prepared,
};
use crate::wire::{Line, MAX_MESSAGE_BYTES, write_line};

#[derive(serde::Serialize)]
struct SuccessResponse<'id, T: ?Sized> {
    id: &'id Value,
    ok: bool,
    result: &'id T,
}

#[derive(serde::Serialize)]
struct ErrorResponse<'id> {
    id: &'id Value,
    ok: bool,
    error: &'id QueryError,
}

pub(crate) fn run_with_profile(
    profile: CompilerProfile,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.serve");
    run_with_limits(profile, input, output, MAX_MESSAGE_BYTES)
}

fn run_with_limits(
    profile: CompilerProfile,
    input: &mut dyn BufRead,
    output: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    let mut service = Service::new();
    write_line(output, &banner())?;

    loop {
        let line = match crate::wire::read_line_with_limit(input, message_limit)? {
            Line::Bytes(line) => line,
            Line::Eof => return Ok(()),
            Line::TooLong => {
                respond_error(
                    output,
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
                respond_error(output, &Value::Null, &format!("bad request: {error}"))?;
                continue;
            }
        };
        let id = request.get("id").cloned().unwrap_or(Value::Null);
        let method = request.get("method").and_then(Value::as_str).unwrap_or("");
        if method == "shutdown" {
            respond_success(output, &id, &json!({ "ok": true }))?;
            return Ok(());
        }
        let params = request.get("params").cloned().unwrap_or_else(|| json!({}));
        let operation = CompilerRequest::new(profile);
        let prepared =
            service.call_prepared_with_request(&operation, method, &params, &[], |answer| {
                prepare_response(&operation, &id, answer)
            });
        match prepared {
            Ok(payload) => write_line(output, &payload)?,
            Err(error) => respond_with_request(output, &operation, &id, error)?,
        }
    }
}

fn banner() -> Value {
    json!({
        "service": "wzi",
        "version": env!("CARGO_PKG_VERSION"),
        "queries": QUERIES.iter().map(query_description).collect::<Vec<_>>(),
    })
}

fn respond_error<E: serde::Serialize + ?Sized>(
    output: &mut dyn Write,
    id: &Value,
    error: &E,
) -> std::io::Result<()> {
    write_line(output, &json!({ "id": id, "ok": false, "error": error }))
}

fn respond_success(output: &mut dyn Write, id: &Value, result: &Value) -> std::io::Result<()> {
    write_line(output, &json!({ "id": id, "ok": true, "result": result }))
}

fn prepare_response<T: serde::Serialize + ?Sized>(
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

fn respond_with_request(
    output: &mut dyn Write,
    request: &CompilerRequest,
    id: &Value,
    error: QueryError,
) -> std::io::Result<()> {
    let prepared = publish_when_prepared(
        request,
        prepare_query_error(request, error, |error| {
            Ok(prepare_json(
                request,
                &ErrorResponse {
                    id,
                    ok: false,
                    error,
                },
            )?)
        }),
    );
    match prepared {
        Ok(payload) => write_line(output, &payload),
        Err(refusal) => respond_error(output, id, &refusal),
    }
}

fn query_description(query: &Query) -> Value {
    json!({
        "name": query.name,
        "summary": query.summary,
        "params": query.params
            .iter()
            .map(|param| {
                let kind = match param.kind {
                    ParamKind::String => "string",
                    ParamKind::UnsignedInteger => "non-negative integer",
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
    })
}

#[cfg(test)]
pub(super) mod test_support;

#[cfg(test)]
mod tests;
