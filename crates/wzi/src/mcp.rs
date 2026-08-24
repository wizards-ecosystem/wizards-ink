//! `wzi mcp` — the Model Context Protocol over the same queries.
//!
//! An agent's loop is generate → compile → read structured diagnostics → fix,
//! so the tools it needs are the ones an IDE needs, in a different envelope
//! ([docs/design/compiler-architecture.md]). Every tool below is one entry in
//! [`crate::queries::QUERIES`] — the list is generated from it, so a query the
//! CLI gains is a tool the agent gains.

use std::io::{BufRead, Write};

use serde_json::{Value, json};

use crate::queries::{QUERIES, Service};

const PROTOCOL: &str = "2025-06-18";

pub fn run(input: &mut dyn BufRead, out: &mut dyn Write) -> std::io::Result<()> {
    let mut service = Service::new();
    let mut line = String::new();
    loop {
        line.clear();
        if input.read_line(&mut line)? == 0 {
            return Ok(());
        }
        if line.trim().is_empty() {
            continue;
        }
        let Ok(message): Result<Value, _> = serde_json::from_str(&line) else {
            continue;
        };
        let id = message.get("id").cloned();
        let method = message.get("method").and_then(Value::as_str).unwrap_or("");
        let params = message.get("params").cloned().unwrap_or_else(|| json!({}));

        match method {
            "initialize" => reply(
                out,
                id,
                json!({
                    "protocolVersion": PROTOCOL,
                    "capabilities": { "tools": { "listChanged": false } },
                    "serverInfo": { "name": "wzi", "version": env!("CARGO_PKG_VERSION") },
                    "instructions": "Ask the Wizzy compiler what it knows. Call `open` \
                                     with a `file` first, then `diagnostics`, `typeAt`, \
                                     `allowedEffects`, `symbols`, or `explain`.",
                }),
            )?,
            "notifications/initialized" => {}
            "tools/list" => reply(out, id, json!({ "tools": tools() }))?,
            "tools/call" => {
                let name = params.get("name").and_then(Value::as_str).unwrap_or("");
                let arguments = params
                    .get("arguments")
                    .cloned()
                    .unwrap_or_else(|| json!({}));
                let outcome = service.call(name, &arguments);
                reply(out, id, tool_result(outcome))?;
            }
            "ping" => reply(out, id, json!({}))?,
            _ => {
                if let Some(id) = id {
                    write_line(
                        out,
                        &json!({
                            "jsonrpc": "2.0",
                            "id": id,
                            "error": { "code": -32601, "message": format!("no method `{method}`") },
                        }),
                    )?;
                }
            }
        }
    }
}

/// The tool list, generated from the query table so the two cannot disagree.
fn tools() -> Vec<Value> {
    QUERIES
        .iter()
        .map(|query| {
            let mut properties = serde_json::Map::new();
            let mut required = Vec::new();
            for (name, is_required, about) in query.params {
                let kind = if *name == "line" || *name == "column" {
                    "integer"
                } else {
                    "string"
                };
                properties.insert(
                    (*name).to_string(),
                    json!({ "type": kind, "description": about }),
                );
                if *is_required {
                    required.push(*name);
                }
            }
            json!({
                "name": query.name,
                "description": query.summary,
                "inputSchema": {
                    "type": "object",
                    "properties": properties,
                    "required": required,
                },
            })
        })
        .collect()
}

/// MCP wants text content plus a structured twin. Sending both is what lets a
/// model read the answer and a program parse it.
fn tool_result(outcome: Result<Value, String>) -> Value {
    match outcome {
        Ok(value) => {
            let text = serde_json::to_string_pretty(&value).unwrap_or_else(|_| value.to_string());
            json!({
                "content": [{ "type": "text", "text": text }],
                "structuredContent": value,
                "isError": false,
            })
        }
        Err(error) => json!({
            "content": [{ "type": "text", "text": error }],
            "isError": true,
        }),
    }
}

fn reply(out: &mut dyn Write, id: Option<Value>, result: Value) -> std::io::Result<()> {
    let Some(id) = id else {
        return Ok(());
    };
    write_line(
        out,
        &json!({ "jsonrpc": "2.0", "id": id, "result": result }),
    )
}

fn write_line(out: &mut dyn Write, payload: &Value) -> std::io::Result<()> {
    writeln!(out, "{payload}")?;
    out.flush()
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use serde_json::{Value, json};

    use crate::serve::tests::{PROGRAM, scratch};

    fn talk(messages: &[Value]) -> Vec<Value> {
        let mut input = String::new();
        for message in messages {
            input.push_str(&message.to_string());
            input.push('\n');
        }
        let mut out = Vec::new();
        super::run(&mut Cursor::new(input.into_bytes()), &mut out).expect("the server runs");
        String::from_utf8(out)
            .expect("utf-8")
            .lines()
            .map(|line| serde_json::from_str(line).expect("one object per line"))
            .collect()
    }

    #[test]
    fn the_tool_list_is_the_query_table() {
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/list" }),
        ]);
        assert_eq!(out[0]["result"]["protocolVersion"], json!(super::PROTOCOL));
        let tools = out[1]["result"]["tools"].as_array().expect("tools");
        assert_eq!(tools.len(), crate::queries::QUERIES.len());
        let open = tools
            .iter()
            .find(|t| t["name"] == json!("open"))
            .expect("open");
        assert_eq!(
            open["inputSchema"]["properties"]["file"]["type"],
            json!("string")
        );
        let type_at = tools
            .iter()
            .find(|t| t["name"] == json!("typeAt"))
            .expect("typeAt");
        assert_eq!(
            type_at["inputSchema"]["properties"]["line"]["type"],
            json!("integer")
        );
        assert_eq!(
            type_at["inputSchema"]["required"],
            json!(["file", "line", "column"])
        );
    }

    #[test]
    fn a_tool_call_answers_in_both_shapes() {
        let file = scratch("mcp.wzi", PROGRAM);
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "open", "arguments": { "file": file } },
            }),
            json!({
                "jsonrpc": "2.0", "id": 3, "method": "tools/call",
                "params": {
                    "name": "allowedEffects",
                    "arguments": { "file": file, "line": 6, "column": 10 },
                },
            }),
        ]);
        let answer = &out[2]["result"];
        assert_eq!(answer["isError"], json!(false));
        assert_eq!(
            answer["structuredContent"]["allowed_effects"],
            json!(["io"])
        );
        // The text twin is what a model reads; the structure is what a program
        // parses. Both, always.
        assert!(
            answer["content"][0]["text"]
                .as_str()
                .expect("text")
                .contains("io")
        );
    }

    #[test]
    fn an_unknown_tool_is_reported_inside_the_result() {
        let out = talk(&[
            json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
            json!({
                "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": "nonsense", "arguments": {} },
            }),
        ]);
        // A tool that fails is a result the model can read and recover from,
        // not a protocol error that ends the conversation.
        assert_eq!(out[1]["result"]["isError"], json!(true));
        assert!(out[1]["error"].is_null());
    }
}
