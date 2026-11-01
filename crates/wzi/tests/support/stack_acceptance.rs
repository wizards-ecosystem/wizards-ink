use std::fmt::Write as _;
use std::io::Cursor;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use serde_json::{Value, json};
use wizc::compiler_control::CompilerProfile;
use wizc::stack_profile::{Report, inputs, measure};

struct Scratch(PathBuf);

impl Scratch {
    fn new(source: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "wzi-stack-profile-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).expect("unique protocol workspace");
        std::fs::write(path.join("main.wzi"), source).expect("lawful source");
        Self(path)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(self.0.join("main.wzi"));
        let _ = std::fs::remove_dir(&self.0);
    }
}

pub(super) fn exercise() -> Vec<Report> {
    let mut reports = Vec::new();
    for (label, source) in inputs::cases() {
        for service in ["lsp", "mcp", "serve"] {
            let ((), report) = measure(format!("{service}/{label}"), || match service {
                "lsp" => lsp(&source),
                "mcp" => query_service(&source, true),
                "serve" => query_service(&source, false),
                _ => unreachable!(),
            });
            let entry = match service {
                "lsp" => "service.lsp",
                "mcp" => "service.mcp",
                "serve" => "service.serve",
                _ => unreachable!(),
            };
            for phase in [
                entry,
                "syntax.parse",
                "lower.walk",
                "check.infer",
                "query.hover",
                "query.edit",
                "fmt.build",
            ] {
                assert!(report.sites.contains_key(phase), "{label}: missing {phase}");
            }
            reports.push(report);
        }
    }
    reports
}

fn position(source: &str) -> Value {
    let at = source
        .rfind("value")
        .or_else(|| source.rfind("limit"))
        .expect("query name");
    let before = &source[..at];
    json!({
        "line": before.bytes().filter(|byte| *byte == b'\n').count(),
        "character": before.rsplit('\n').next().expect("line").len(),
    })
}

fn lsp(source: &str) {
    let uri = "untitled:wizzy-stack-profile";
    let requests = [
        json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "initialized", "params": {} }),
        json!({ "jsonrpc": "2.0", "method": "textDocument/didOpen", "params": {
            "textDocument": { "uri": uri, "languageId": "wizzy", "version": 1, "text": source }
        }}),
        json!({ "jsonrpc": "2.0", "id": 2, "method": "textDocument/hover", "params": {
            "textDocument": { "uri": uri }, "position": position(source)
        }}),
        json!({ "jsonrpc": "2.0", "id": 3, "method": "textDocument/formatting", "params": {
            "textDocument": { "uri": uri }, "options": { "tabSize": 4, "insertSpaces": true }
        }}),
        json!({ "jsonrpc": "2.0", "method": "textDocument/didChange", "params": {
            "textDocument": { "uri": uri, "version": 2 }, "contentChanges": [{ "text": source }]
        }}),
        json!({ "jsonrpc": "2.0", "id": 4, "method": "shutdown", "params": null }),
        json!({ "jsonrpc": "2.0", "method": "exit" }),
    ];
    let mut input = Vec::new();
    for request in requests {
        let body = serde_json::to_vec(&request).expect("request JSON");
        input.extend_from_slice(format!("Content-Length: {}\r\n\r\n", body.len()).as_bytes());
        input.extend(body);
    }
    let mut output = Vec::new();
    crate::lsp::run_with_profile(CompilerProfile::default(), Cursor::new(input), &mut output)
        .expect("ordinary LSP calls");
    let mut rest = output.as_slice();
    let mut responses = Vec::<Value>::new();
    while !rest.is_empty() {
        let boundary = rest
            .windows(4)
            .position(|bytes| bytes == b"\r\n\r\n")
            .expect("frame header");
        let header = std::str::from_utf8(&rest[..boundary]).expect("UTF-8 header");
        let length: usize = header
            .strip_prefix("Content-Length: ")
            .expect("length header")
            .parse()
            .expect("byte count");
        let start = boundary + 4;
        responses
            .push(serde_json::from_slice(&rest[start..start + length]).expect("response JSON"));
        rest = &rest[start + length..];
    }
    for response in &responses {
        assert!(response.get("error").is_none(), "{response}");
        if response["method"] == "textDocument/publishDiagnostics" {
            assert_eq!(response["params"]["diagnostics"], json!([]));
        }
    }
    assert!(
        responses
            .iter()
            .any(|response| response["method"] == "textDocument/publishDiagnostics")
    );
    let hover = responses
        .iter()
        .find(|response| response["id"] == 2)
        .expect("hover response");
    assert!(!hover["result"].is_null());
    let formatted = responses
        .iter()
        .find(|response| response["id"] == 3)
        .expect("format response");
    assert!(formatted["result"].is_array());
}

fn query_service(source: &str, mcp: bool) {
    let scratch = Scratch::new(source);
    let file = scratch.0.join("main.wzi");
    let at = position(source);
    let calls = [
        ("open", json!({ "file": file })),
        ("diagnostics", json!({})),
        (
            "hover",
            json!({ "file": file, "line": at["line"], "column": at["character"] }),
        ),
        ("format", json!({ "file": file })),
        ("edit", json!({ "file": file, "source": source })),
        ("diagnostics", json!({})),
    ];
    let mut requests = if mcp {
        vec![
            json!({ "jsonrpc": "2.0", "id": 0, "method": "initialize", "params": {
                "protocolVersion": "2025-11-25", "capabilities": {},
                "clientInfo": { "name": "wizzy-stack-profile", "version": "1" }
            }}),
            json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
        ]
    } else {
        Vec::new()
    };
    for (index, (method, params)) in calls.into_iter().enumerate() {
        let id = index + 1;
        requests.push(if mcp {
            json!({ "jsonrpc": "2.0", "id": id, "method": "tools/call", "params": {
                "name": method, "arguments": params
            }})
        } else {
            json!({ "id": id, "method": method, "params": params })
        });
    }
    let input = requests.iter().fold(String::new(), |mut input, request| {
        writeln!(input, "{request}").unwrap();
        input
    });
    let mut output = Vec::new();
    if mcp {
        crate::mcp::run_with_profile(
            CompilerProfile::default(),
            &scratch.0,
            &mut Cursor::new(input),
            &mut output,
        )
        .expect("ordinary MCP calls");
    } else {
        crate::serve::run_with_profile(
            CompilerProfile::default(),
            &mut Cursor::new(input),
            &mut output,
        )
        .expect("ordinary query calls");
    }
    let output = String::from_utf8(output).expect("UTF-8 responses");
    let responses: Vec<Value> = output
        .lines()
        .map(|line| serde_json::from_str(line).expect("response JSON"))
        .collect();
    for id in 1..=6 {
        let response = responses
            .iter()
            .find(|response| response["id"] == id)
            .expect("query response");
        let result = if mcp {
            assert!(response.get("error").is_none(), "{response}");
            assert_eq!(response["result"]["isError"], false, "{response}");
            &response["result"]["structuredContent"]
        } else {
            assert_eq!(response["ok"], true, "{response}");
            &response["result"]
        };
        match id {
            2 | 6 if mcp => assert_eq!(*result, json!({ "result": [] })),
            2 | 6 => assert_eq!(*result, json!([])),
            3 => assert!(!result.is_null()),
            4 => assert!(result["text"].is_string()),
            _ => {}
        }
    }
}
