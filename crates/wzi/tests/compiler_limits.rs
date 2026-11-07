use std::fmt::Write as _;
use std::io::Write;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};

use serde_json::{Value, json};

const REQUEST_STOP: &str = "compiler operation exceeded its declared resource limits";

struct Project(PathBuf);

impl Project {
    fn new() -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let path = std::env::temp_dir().join(format!(
            "wzi-compiler-limits-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir(&path).unwrap();
        std::fs::write(path.join("main.wzi"), "fn main() {}\n").unwrap();
        Self(path)
    }

    fn run(&self, args: &[&str], input: &[u8]) -> Output {
        let script = self.0.join("input");
        std::fs::write(&script, input).unwrap();
        Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&self.0)
            .args(args)
            .stdin(Stdio::from(std::fs::File::open(script).unwrap()))
            .output()
            .unwrap()
    }

    fn source(&self) -> String {
        std::fs::read_to_string(self.0.join("main.wzi")).unwrap()
    }
}

impl Drop for Project {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}

fn text(output: &Output) -> String {
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn lines(messages: &[Value]) -> Vec<u8> {
    messages
        .iter()
        .fold(String::new(), |mut text, message| {
            writeln!(text, "{message}").unwrap();
            text
        })
        .into_bytes()
}

fn frames(messages: &[Value]) -> Vec<u8> {
    let mut output = Vec::new();
    for message in messages {
        let body = serde_json::to_vec(message).unwrap();
        write!(output, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
        output.extend(body);
    }
    output
}

fn replies(output: &Output) -> Vec<Value> {
    assert!(output.status.success(), "{}", text(output));
    assert!(output.stderr.is_empty(), "{}", text(output));
    String::from_utf8(output.stdout.clone())
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

#[test]
fn cli_profiles_reject_unknown_duplicate_and_unsupported_fields_before_loading() {
    let project = Project::new();
    for profile in [
        r#"{"work":-1}"#,
        r#"{"work":1,"work":2}"#,
        r#"{"typo":1}"#,
        r#"{"work":4294967297}"#,
    ] {
        let output = project.run(&["check", "absent.wzi", "--compiler-limits", profile], &[]);
        assert_eq!(output.status.code(), Some(2), "{}", text(&output));
        assert!(output.stdout.is_empty(), "{}", text(&output));
        assert!(text(&output).contains("invalid value"), "{}", text(&output));
    }
}

#[test]
fn checking_consumes_declared_limits_and_keeps_its_output_format() {
    let project = Project::new();
    for format in ["human", "json", "sarif"] {
        let default = project.run(&["check", "main.wzi", "--format", format], &[]);
        let explicit = project.run(
            &[
                "check",
                "main.wzi",
                "--format",
                format,
                "--compiler-limits",
                "{}",
            ],
            &[],
        );
        assert!(default.status.success(), "{}", text(&default));
        assert_eq!(default.stdout, explicit.stdout);
        assert_eq!(default.stderr, explicit.stderr);
        for (field, stop) in [
            ("source_bytes", "the program exceeds the declared"),
            ("operation_source_bytes", REQUEST_STOP),
            ("modules", "the program exceeds the declared"),
            ("program_targets", REQUEST_STOP),
            ("work", REQUEST_STOP),
            ("storage", REQUEST_STOP),
            ("answer_bytes", "the answer exceeds the declared"),
        ] {
            let profile = json!({ field: 0 }).to_string();
            let stopped = project.run(
                &[
                    "check",
                    "main.wzi",
                    "--format",
                    format,
                    "--compiler-limits",
                    &profile,
                ],
                &[],
            );
            assert!(
                !stopped.status.success(),
                "accepted {profile}: {}",
                text(&stopped)
            );
            let named = format!("`{field}`");
            assert!(
                text(&stopped).contains(stop) && text(&stopped).contains(&named),
                "{}",
                text(&stopped)
            );
            if format != "human" {
                serde_json::from_slice::<Value>(&stopped.stdout).expect("machine-readable refusal");
            }
        }
    }
    std::fs::write(project.0.join("main.wzi"), "fn main() { missing() }\n").unwrap();
    let stopped = project.run(
        &[
            "check",
            "main.wzi",
            "--json",
            "--compiler-limits",
            r#"{"diagnostics":0}"#,
        ],
        &[],
    );
    assert!(
        text(&stopped).contains("compiler-answer-limit"),
        "{}",
        text(&stopped)
    );
    std::fs::write(
        project.0.join("main.wzi"),
        "import helper\nfn main() { let _ = helper.value() }\n",
    )
    .unwrap();
    std::fs::write(
        project.0.join("helper.wzi"),
        "pub fn value() -> Int { 1 }\n",
    )
    .unwrap();
    let accepted = project.run(&["check", "main.wzi"], &[]);
    assert!(accepted.status.success(), "{}", text(&accepted));
    let stopped = project.run(
        &[
            "check",
            "main.wzi",
            "--json",
            "--compiler-limits",
            r#"{"import_edges":0}"#,
        ],
        &[],
    );
    assert!(
        text(&stopped).contains("compiler-program-limit"),
        "{}",
        text(&stopped)
    );
}

#[test]
fn formatting_refuses_source_size_before_reading_invalid_bytes_beyond_the_limit() {
    let project = Project::new();
    let source = [b'/', b'/', b' ', 0xff];
    std::fs::write(project.0.join("main.wzi"), source).unwrap();
    let refused = project.run(
        &[
            "fmt",
            "main.wzi",
            "--json",
            "--compiler-limits",
            r#"{"source_bytes":1}"#,
        ],
        &[],
    );
    let answer: Value = serde_json::from_slice(&refused.stdout).unwrap();
    assert_eq!(
        answer["error"]["code"],
        "compiler-program-limit",
        "{}",
        text(&refused)
    );
    assert_eq!(std::fs::read(project.0.join("main.wzi")).unwrap(), source);
    let invalid = project.run(&["fmt", "main.wzi", "--json"], &[]);
    let answer: Value = serde_json::from_slice(&invalid.stdout).unwrap();
    assert_eq!(
        answer["problems"][0]["code"],
        "cannot-read",
        "{}",
        text(&invalid)
    );
    std::fs::write(project.0.join("main.wzi"), "fn main(){ }\n").unwrap();
    let accepted = project.run(
        &[
            "fmt",
            "main.wzi",
            "--compiler-limits",
            r#"{"source_bytes":13}"#,
        ],
        &[],
    );
    assert!(accepted.status.success(), "{}", text(&accepted));
    assert_eq!(project.source(), "fn main() {}\n");
}

#[test]
fn formatting_keeps_load_errors_local_to_each_file() {
    let project = Project::new();
    let invalid = project.0.join("a.wzi");
    let valid = project.0.join("b.wzi");
    std::fs::write(&invalid, [0xff]).unwrap();
    std::fs::write(&valid, "fn value(){ }\n").unwrap();

    let output = project.run(&["fmt", "a.wzi", "b.wzi", "--check", "--json"], &[]);
    assert!(!output.status.success(), "{}", text(&output));
    assert!(output.stderr.is_empty(), "{}", text(&output));
    let answer: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["checked"], 2, "{}", text(&output));
    assert_eq!(answer["changed"], json!(["b.wzi"]));
    assert_eq!(answer["problems"][0]["file"], "a.wzi");
    assert_eq!(answer["problems"][0]["code"], "cannot-read");
    assert_eq!(std::fs::read(&invalid).unwrap(), [0xff]);
    assert_eq!(std::fs::read_to_string(&valid).unwrap(), "fn value(){ }\n");
}

#[test]
fn an_output_refusal_cannot_publish_a_format_or_fix() {
    let project = Project::new();
    for command in ["fmt", "fix"] {
        for json in [false, true] {
            let before = if command == "fmt" {
                "fn main(){ }\n"
            } else {
                "fn main() { print(\"hello\") }\n"
            };
            std::fs::write(project.0.join("main.wzi"), before).unwrap();
            let mut args = vec![
                command,
                "main.wzi",
                "--compiler-limits",
                r#"{"answer_bytes":0}"#,
            ];
            if json {
                args.push("--json");
            }
            let refused = project.run(&args, &[]);
            assert!(!refused.status.success(), "{}", text(&refused));
            assert!(
                text(&refused)
                    .contains("the answer exceeds the declared `answer_bytes` limit of 0"),
                "{}",
                text(&refused)
            );
            assert_eq!(project.source(), before);
            assert!(std::fs::read_dir(&project.0).unwrap().all(|entry| {
                !entry
                    .unwrap()
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".wzi-")
            }));
            args[3] = "{}";
            let accepted = project.run(&args, &[]);
            assert!(accepted.status.success(), "{}", text(&accepted));
            assert_ne!(project.source(), before);
        }
    }
}

#[test]
fn service_profiles_apply_to_each_request_and_keep_the_session_alive() {
    let project = Project::new();
    let script = lines(&[
        json!({"id":1,"method":"open","params":{"file":"main.wzi"}}),
        json!({"id":2,"method":"open","params":{"file":"main.wzi"}}),
        json!({"id":3,"method":"shutdown"}),
    ]);
    for profile in ["{}", r#"{"work":0}"#] {
        let output = project.run(&["serve", "--compiler-limits", profile], &script);
        let values = replies(&output);
        for value in &values[1..3] {
            assert_eq!(value["ok"], profile == "{}", "{value}");
            if profile != "{}" {
                assert_eq!(value["error"]["code"], "compiler-budget-exceeded");
            }
        }
        assert_eq!(values[3]["ok"], true);
    }
}

#[test]
fn a_service_edit_refusal_preserves_the_published_program() {
    let project = Project::new();
    let file = project
        .0
        .join("main.wzi")
        .to_string_lossy()
        .replace('\\', "/");
    let script = lines(&[
        json!({"id":1,"method":"open","params":{"file":file}}),
        json!({"id":2,"method":"edit","params":{"file":file,"source":"fn main() { missing() }\n"}}),
        json!({"id":3,"method":"diagnostics","params":{}}),
        json!({"id":4,"method":"edit","params":{"file":file,"source":"fn main() { }\n"}}),
        json!({"id":5,"method":"diagnostics","params":{}}),
    ]);
    let output = project.run(
        &["serve", "--compiler-limits", r#"{"diagnostics":0}"#],
        &script,
    );
    let values = replies(&output);
    assert_eq!(values[1]["ok"], true, "{}", text(&output));
    assert_eq!(
        values[2]["error"]["code"],
        "compiler-answer-limit",
        "{}",
        text(&output)
    );
    assert_eq!(values[3]["result"], json!([]), "{}", text(&output));
    assert_eq!(values[4]["ok"], true, "{}", text(&output));
    assert_eq!(values[5]["result"], json!([]), "{}", text(&output));
    assert_eq!(project.source(), "fn main() {}\n");
}

#[test]
fn both_mcp_eras_consume_the_selected_profile() {
    let project = Project::new();
    for modern in [false, true] {
        let meta = json!({
            "io.modelcontextprotocol/protocolVersion":"2026-07-28",
            "io.modelcontextprotocol/clientCapabilities":{},
        });
        let mut script = if modern {
            vec![]
        } else {
            vec![
                json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-11-25","capabilities":{},"clientInfo":{"name":"limits","version":"1"}}}),
                json!({"jsonrpc":"2.0","method":"notifications/initialized"}),
            ]
        };
        for id in [2, 3] {
            let mut params = json!({"name":"open","arguments":{"file":"main.wzi"}});
            if modern {
                params["_meta"] = meta.clone();
            }
            script.push(json!({"jsonrpc":"2.0","id":id,"method":"tools/call","params":params}));
        }
        for profile in ["{}", r#"{"work":0}"#] {
            let output = project.run(&["mcp", "--compiler-limits", profile], &lines(&script));
            let values = replies(&output);
            for value in values
                .iter()
                .filter(|value| value["id"] == 2 || value["id"] == 3)
            {
                assert_eq!(value["result"]["isError"], profile != "{}", "{value}");
                if profile != "{}" {
                    assert!(
                        value.to_string().contains("compiler-budget-exceeded"),
                        "{value}"
                    );
                }
            }
            assert_eq!(
                values
                    .iter()
                    .filter(|value| value["id"] == 2 || value["id"] == 3)
                    .count(),
                2
            );
        }
    }
}

#[test]
fn lsp_initialization_consumes_the_selected_profile() {
    let project = Project::new();
    let script = frames(&[
        json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"capabilities":{}}}),
        json!({"jsonrpc":"2.0","method":"exit"}),
    ]);
    let accepted = project.run(&["lsp", "--compiler-limits", "{}"], &script);
    assert!(
        text(&accepted).contains("serverInfo"),
        "{}",
        text(&accepted)
    );
    let refused = project.run(
        &["lsp", "--compiler-limits", r#"{"answer_bytes":0}"#],
        &script,
    );
    assert!(
        text(&refused).contains("compiler-answer-limit"),
        "{}",
        text(&refused)
    );
    assert!(!text(&refused).contains("serverInfo"), "{}", text(&refused));
}

#[test]
fn every_round_of_a_fix_counts_the_edges_of_one_program() {
    let project = Project::new();
    let before = include_str!("fixtures/compiler_limits/fix_main.wzi");
    std::fs::write(project.0.join("main.wzi"), before).unwrap();
    std::fs::write(
        project.0.join("helper.wzi"),
        include_str!("fixtures/compiler_limits/value.wzi"),
    )
    .unwrap();
    let fixed = project.run(
        &[
            "fix",
            "main.wzi",
            "--compiler-limits",
            r#"{"import_edges":1}"#,
        ],
        &[],
    );
    assert!(fixed.status.success(), "{}", text(&fixed));
    assert!(project.source().contains("uses"), "{}", project.source());
    std::fs::write(project.0.join("main.wzi"), before).unwrap();
    let refused = project.run(
        &[
            "fix",
            "main.wzi",
            "--compiler-limits",
            r#"{"import_edges":0}"#,
        ],
        &[],
    );
    assert!(
        text(&refused).contains("`import_edges` limit of 0"),
        "{}",
        text(&refused)
    );
    assert_eq!(project.source(), before);
}

#[test]
fn an_edit_shared_by_two_programs_counts_the_modules_of_each_alone() {
    let importing = include_str!("fixtures/compiler_limits/imports_shared.wzi");
    // Each program's answer holds four diagnostics, its own two uses of the reserved `shared` and the
    // edit's two `no-semicolons`, so each fits a limit of four alone and neither fits three.
    let semicolons = "pub fn value() -> Int {\n    let x = 2;\n    let y = x;\n    y\n}\n";
    for (profile, edited, accepted) in [
        (
            r#"{"modules":3}"#,
            include_str!("fixtures/compiler_limits/value_edited.wzi"),
            true,
        ),
        (r#"{"diagnostics":4}"#, semicolons, true),
        (r#"{"diagnostics":3}"#, semicolons, false),
    ] {
        let project = Project::new();
        std::fs::write(project.0.join("a.wzi"), importing).unwrap();
        std::fs::write(project.0.join("b.wzi"), importing).unwrap();
        std::fs::write(
            project.0.join("shared.wzi"),
            include_str!("fixtures/compiler_limits/value.wzi"),
        )
        .unwrap();
        let script = lines(&[
            json!({"id":1,"method":"open","params":{"file":"a.wzi"}}),
            json!({"id":2,"method":"open","params":{"file":"b.wzi"}}),
            json!({"id":3,"method":"edit","params":{"file":"shared.wzi","source":edited}}),
            json!({"id":4,"method":"shutdown"}),
        ]);
        let output = project.run(&["serve", "--compiler-limits", profile], &script);
        let values = replies(&output);
        for value in &values[1..3] {
            assert_eq!(value["ok"], true, "{profile}: {value}");
        }
        let edit = &values[3];
        assert_eq!(edit["ok"], accepted, "{profile}: {edit}");
        if !accepted {
            assert_eq!(edit["error"]["code"], "compiler-answer-limit", "{edit}");
        }
    }
}

#[test]
fn a_fix_counts_the_diagnostics_of_the_one_answer_it_gives() {
    let missing = (0..5).fold(String::new(), |mut text, at| {
        writeln!(text, "pub fn f{at}() {{ missing() }}").unwrap();
        text
    });
    let limit = |diagnostics: u64| json!({ "diagnostics": diagnostics }).to_string();
    for renamed in ["", "pub fn parseURL() {}\n"] {
        let project = Project::new();
        let main = project.0.join("src").join("main.wzi");
        std::fs::create_dir(project.0.join("src")).unwrap();
        std::fs::write(&main, format!("{missing}{renamed}fn main() {{}}\n")).unwrap();
        let holds = |diagnostics: u64| {
            let checked = project.run(&["check", "--compiler-limits", &limit(diagnostics)], &[]);
            !text(&checked).contains("the answer exceeds the declared")
        };
        assert!(holds(8));
        if renamed.is_empty() {
            assert!(holds(5) && !holds(4));
        }
        let fixed = project.run(&["fix", "--compiler-limits", &limit(8)], &[]);
        assert!(fixed.status.success(), "{}", text(&fixed));
        let source = std::fs::read_to_string(&main).unwrap();
        assert_eq!(
            source.contains("parse_url"),
            !renamed.is_empty(),
            "{source}"
        );
    }
}

#[test]
fn a_program_limit_names_one_field_from_a_file_and_from_its_project() {
    type Shape = (
        &'static [(&'static str, &'static str)],
        &'static str,
        Option<&'static str>,
    );
    let shapes: [Shape; 3] = [
        (
            &[
                ("src/main", "import a\nimport b\n"),
                ("src/a", ""),
                ("src/b", ""),
            ],
            r#"{"modules":2,"import_edges":1}"#,
            Some("`import_edges` limit of"),
        ),
        (
            &[
                ("src/main", "import b\nimport c\n"),
                ("src/b", "import d\n"),
                ("src/c", "import d\n"),
                ("src/d", ""),
            ],
            r#"{"modules":3,"import_edges":3}"#,
            Some("`import_edges` limit of"),
        ),
        (
            &[("src/main", ""), ("tests/t", "")],
            r#"{"modules":2}"#,
            None,
        ),
    ];
    for (modules, profile, refusal) in shapes {
        let project = Project::new();
        for (path, imports) in modules {
            let body = if path.ends_with("main") {
                "fn main() {}\n"
            } else {
                "pub fn value() -> Int { 1 }\n"
            };
            let file = project.0.join(format!("{path}.wzi"));
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, format!("{imports}{body}")).unwrap();
        }
        for args in [&["check", "src/main.wzi"][..], &["check"]] {
            let args = [args, &["--compiler-limits", profile]].concat();
            let output = project.run(&args, &[]);
            match refusal {
                Some(refusal) => assert!(
                    text(&output).contains(refusal),
                    "{args:?}: {}",
                    text(&output)
                ),
                None => assert!(output.status.success(), "{args:?}: {}", text(&output)),
            }
        }
    }
}
