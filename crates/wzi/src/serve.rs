//! `wzi serve`: the query service over stdio.
//!
//! One JSON object per line in, one per line out. No framing to get wrong, no
//! transport to install: a shell pipeline, a test, or an agent can all speak it
//! with `echo`. MCP exposes this catalogue in its protocol envelope; LSP maps
//! its supported editor operations through the same compiler service.

use std::io::{BufRead, Write};

use serde_json::{Value, json};
use wizc::compiler_control::{CompilerProfile, CompilerRequest};

use crate::queries::{ParamRule, ParamType, QUERIES, QueryError, Service, prepare_query_error};
use crate::wire::{Line, MAX_MESSAGE_BYTES};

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

#[cfg(test)]
pub(crate) fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    run_with_profile(CompilerProfile::default(), input, out)
}

pub(crate) fn run_with_profile(
    profile: CompilerProfile,
    input: &mut dyn BufRead,
    out: &mut dyn Write,
) -> std::io::Result<()> {
    #[cfg(feature = "stack-profile")]
    wizc::stack_profile::sample("service.serve");
    run_with_limits(profile, input, out, MAX_MESSAGE_BYTES)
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

fn respond_error<E: serde::Serialize + ?Sized>(
    out: &mut dyn Write,
    id: &Value,
    error: &E,
) -> std::io::Result<()> {
    let payload = json!({ "id": id, "ok": false, "error": error });
    writeln!(out, "{payload}")?;
    out.flush()
}

fn respond_success(out: &mut dyn Write, id: &Value, result: Value) -> std::io::Result<()> {
    let payload = json!({ "id": id, "ok": true, "result": result });
    writeln!(out, "{payload}")?;
    out.flush()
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

fn prepare_json<T: serde::Serialize + ?Sized>(
    request: &CompilerRequest,
    value: &T,
) -> Result<String, wizc::compiler_control::CompilerError> {
    let mut answer = request.answer()?;
    answer.push_json(value)?;
    answer.finish()
}

#[cfg(test)]
fn run_with_limit(
    input: &mut dyn BufRead,
    out: &mut dyn Write,
    message_limit: usize,
) -> std::io::Result<()> {
    run_with_limits(CompilerProfile::default(), input, out, message_limit)
}

#[cfg(test)]
#[path = "serve/tests.rs"]
pub(crate) mod tests;
