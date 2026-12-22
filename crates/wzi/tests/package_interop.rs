//! The crucible driven by the commands a person types: the lock hands `wzi run` and `wzi test` the built libraries and the shipped plugin.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};

mod support;

use support::{copy_tree, text, wzi};

const INTEROP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/package-interop");
const PLUGIN: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../examples/v0.3/packages/wizzy_native_build"
);
const NATIVE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../wizc/tests/fixtures/native");

struct World {
    scratch: PathBuf,
    app: PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.scratch);
    }
}

fn built(label: &str) -> World {
    let scratch = std::env::temp_dir().join(format!("wzi-interop-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let base = scratch.join("evals/package-interop");
    let app = base.join("notes");
    copy_tree(&Path::new(INTEROP).join("notes"), &app);
    copy_tree(&Path::new(INTEROP).join("registry"), &base.join("registry"));
    copy_tree(
        Path::new(PLUGIN),
        &scratch.join("examples/v0.3/packages/wizzy_native_build"),
    );
    std::fs::create_dir_all(app.join("out")).unwrap();
    std::fs::create_dir_all(app.join("native/sqlite")).unwrap();
    for file in ["sqlite3.c", "sqlite3.h"] {
        std::fs::copy(
            Path::new(NATIVE).join("sqlite").join(file),
            app.join("native/sqlite").join(file),
        )
        .unwrap();
    }
    copy_tree(&Path::new(NATIVE).join("zstd"), &app.join("native/zstd"));
    let trusted = wzi(&app, &["audit", "--trust"]);
    assert!(trusted.status.success(), "{}", text(&trusted));
    World { scratch, app }
}

fn key(text: &str) -> String {
    wizexec::sha256::sha256_hex(text.as_bytes())
}

const SQLITE: &str = "sqlite_sys.sqlite_binding.sqlite";
const ZSTD: &str = "zstd_sys.zstd_binding.zstd";
const GRANTS: [&str; 10] = [
    "--allow",
    "io",
    "--allow",
    "env",
    "--allow",
    "fs",
    "--allow",
    "ambient",
    "--allow",
    "native:zstd_sys.zstd_binding.zstd",
];

#[test]
fn run_and_test_load_the_locked_libraries_and_the_locked_plugin() {
    let world = built("run");
    let database = world.app.join("notes.db");
    let alpha = key("alpha");
    let get = format!("get:{alpha}");
    let operations = [
        "--",
        database.to_str().unwrap(),
        "out",
        "put:alpha",
        get.as_str(),
        "put:a\u{c}b",
        "put:after",
    ];
    let refused = wzi(
        &world.app,
        &[&["run"][..], &GRANTS[..], &operations[..]].concat(),
    );
    assert_eq!(refused.status.code(), Some(1), "{}", text(&refused));
    assert!(
        text(&refused).contains(&format!(
            "this program uses the opaque-native binding `{SQLITE}`, which runs with full host authority, and you did not allow it"
        )),
        "{}",
        text(&refused)
    );
    assert!(!database.exists(), "main ran under a refused launch");

    let native = format!("native:{SQLITE}");
    let ran = wzi(
        &world.app,
        &[
            &["run", "--allow", native.as_str()][..],
            &GRANTS[..],
            &operations[..],
        ]
        .concat(),
    );
    let shown = text(&ran);
    assert!(ran.status.success(), "{shown}");
    for (class, binding) in [("opaque-native", SQLITE), ("trusted-native", ZSTD)] {
        assert!(
            shown.contains(&format!(
                "warning[unconfined-native]: this launch grants the {class} binding `{binding}`"
            )),
            "{shown}"
        );
    }
    let answers: Vec<&str> = shown
        .lines()
        .filter(|line| !line.starts_with("formatter:") && !line.starts_with("warning["))
        .collect();
    assert_eq!(answers[0], format!("stored {alpha}"), "{shown}");
    assert_eq!(answers[1], "read alpha", "{shown}");
    assert!(answers[2].starts_with("contained ComponentTrap"), "{shown}");
    assert!(
        answers[3].starts_with("stored "),
        "the next instance works: {shown}"
    );

    let tested = wzi(&world.app, &["test"]);
    assert!(tested.status.success(), "{}", text(&tested));

    std::fs::write(
        world.app.join("world.json"),
        r#"{"directories":["out"],"roots":["/"]}"#,
    )
    .unwrap();
    let swept = sweep(&world.app, 12);
    for call in [
        "sqlite.put",
        "sqlite.get",
        "zstd.compress",
        "zstd.decompress",
    ] {
        assert!(
            swept.lines().any(|line| {
                line.starts_with("  injected occurrence")
                    && line.contains(&format!("call: \"{call}\""))
            }),
            "no fault at {call}"
        );
    }
    assert_eq!(swept.matches("  guest failure:").count(), 1);

    // A binding's `uses ambient` row binds its callers, not the launch: the `native:` grant admits it (ADR-0237).
    let unmarked = wzi(
        &world.app,
        &[
            &["run", "--deny-all", "--allow", native.as_str()][..],
            &GRANTS[..6],
            &GRANTS[8..],
            &operations[..],
        ]
        .concat(),
    );
    assert!(unmarked.status.success(), "{}", text(&unmarked));

    std::fs::write(world.app.join("src/main.wzi"), HOPS).unwrap();
    let hops = wzi(
        &world.app,
        &[
            "run", "--allow", "io", "--allow", "fs.read", "--allow", "ambient",
        ],
    );
    assert_eq!(hops.status.code(), Some(1), "{}", text(&hops));
    assert!(
        text(&hops).contains(&format!("uses the opaque-native binding `{SQLITE}`")),
        "{}",
        text(&hops)
    );
}

/// The command fails unless every injected case ends, finishes its cleanup and replays alike.
fn sweep(app: &Path, cases: usize) -> String {
    let swept = wzi(
        app,
        &[
            "test",
            "--fault-matrix",
            "--simulation",
            "world.json",
            "--matrix-report-bytes",
            "268435456",
        ],
    );
    let shown = text(&swept);
    let summary: Vec<&str> = shown
        .lines()
        .filter(|line| line.starts_with("fault matrix"))
        .collect();
    assert!(
        swept.status.success(),
        "{summary:?} {}: {}",
        swept.status,
        String::from_utf8_lossy(&swept.stderr)
    );
    let [line] = summary[..] else {
        panic!("one summary line, not {summary:?}");
    };
    assert!(
        line.contains(&format!(": {cases} cases;"))
            && line.ends_with("execution and replay complete"),
        "{line}"
    );
    shown
}

const HOPS: &str = r#"import sqlite_sys.sqlite_binding

struct Reader {
    read: fn(String) -> Bool uses (ambient, fs.read)
}

fn present(database: String) -> Bool uses ambient, fs.read {
    var packed = Bytes()
    sqlite_binding.sqlite.get(database, "k", &packed).is_ok()
}

let reader = Reader(read: present)

fn through<T>(load: fn() -> T) -> T {
    load()
}

fn main() uses ambient, fs.read, io {
    let found = through(fn() -> Bool { (reader.read)("hops.db") })
    print("{found}")
}
"#;

const REACHES: [(&str, &str); 3] = [
    ("trusted-native", "zstd"),
    ("opaque-native", "sqlite"),
    ("component-enforced", "formatter"),
];

fn collect_reaches(value: &serde_json::Value, found: &mut Vec<(String, String)>) {
    match value {
        serde_json::Value::Object(fields) => {
            if let (Some(class), Some(via)) = (
                fields.get("class").and_then(|class| class.as_str()),
                fields.get("via").and_then(|via| via.as_str()),
            ) {
                found.push((class.to_string(), via.to_string()));
            }
            for field in fields.values() {
                collect_reaches(field, found);
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_reaches(item, found);
            }
        }
        _ => {}
    }
}

#[test]
fn each_foreign_reach_carries_its_evidence_class_on_capabilities_explain_and_doc() {
    let world = built("evidence");
    let capabilities = wzi(&world.app, &["capabilities", "--json"]);
    assert!(capabilities.status.success(), "{}", text(&capabilities));
    let manifest: serde_json::Value = serde_json::from_slice(&capabilities.stdout).expect("JSON");
    let mut found = Vec::new();
    collect_reaches(&manifest, &mut found);
    for (class, name) in REACHES {
        assert!(
            found
                .iter()
                .any(|(c, via)| c == class && via.contains(name)),
            "{class} reach of {name} in {found:?}"
        );
    }

    let explained = wzi(&world.app, &["capabilities", "--explain-evidence"]);
    assert!(explained.status.success(), "{}", text(&explained));
    let table = text(&explained);
    for (class, _) in REACHES {
        assert!(table.contains(class), "{class} in:\n{table}");
    }

    let doc = wzi(&world.app, &["doc", "--private"]);
    assert!(doc.status.success(), "{}", text(&doc));
    let page = text(&doc);
    let notes: Vec<&str> = page
        .split("evidence: ")
        .skip(1)
        .filter_map(|note| note.split('<').next())
        .collect();
    for (class, name) in REACHES {
        assert!(
            notes
                .iter()
                .any(|note| note.starts_with(class) && note.contains(name)),
            "{class} note of {name} in {notes:?}"
        );
    }
}

fn audit_run(world: &World, report: &str) -> (String, serde_json::Value) {
    let database = world.app.join(format!("{report}.db"));
    let path = format!("{report}.json");
    let native = format!("native:{SQLITE}");
    let get = format!("get:{}", key("alpha"));
    let ran = wzi(
        &world.app,
        &[
            &["run", "--audit", path.as_str(), "--allow", native.as_str()][..],
            &GRANTS[..],
            &[
                "--",
                database.to_str().unwrap(),
                "out",
                "put:alpha",
                get.as_str(),
            ][..],
        ]
        .concat(),
    );
    assert!(ran.status.success(), "{}", text(&ran));
    let audit = serde_json::from_slice(&std::fs::read(world.app.join(path)).unwrap()).unwrap();
    (String::from_utf8_lossy(&ran.stderr).into_owned(), audit)
}

fn reached(report: &serde_json::Value, class: &str, name: &str) -> bool {
    report["events"].as_array().unwrap().iter().any(|event| {
        event["evidence"] == class
            && event["operation"]
                .as_str()
                .is_some_and(|operation| operation.starts_with(&format!("{name}.")))
    })
}

#[test]
fn an_audit_report_carries_each_reach_class_and_an_acknowledgment_silences_only_the_warning() {
    let world = built("audit");
    let (stderr, report) = audit_run(&world, "unacknowledged");
    for (class, name) in REACHES {
        assert!(reached(&report, class, name), "{class} event of {name}");
    }
    assert_eq!(
        report["summary"]["unacknowledged"],
        serde_json::json!(["sqlite"])
    );
    assert!(
        stderr.contains("warning[opaque-native]: binding `sqlite` ran with full host authority and is not acknowledged under [audit] in wzi.toml"),
        "{stderr}"
    );

    let manifest = world.app.join("wzi.toml");
    let mut table = std::fs::read_to_string(&manifest).unwrap();
    table.push_str("\n[audit]\nopaque-native = [\"sqlite\"]\n");
    std::fs::write(&manifest, table).unwrap();
    let (stderr, report) = audit_run(&world, "acknowledged");
    assert!(reached(&report, "opaque-native", "sqlite"));
    assert!(report["summary"].get("unacknowledged").is_none());
    assert!(!stderr.contains("warning[opaque-native]"), "{stderr}");
}

fn narrowed(label: &str, restricted: bool) -> (String, serde_json::Value, Vec<Vec<u8>>) {
    use std::io::Read as _;
    let parent = std::env::temp_dir().join(format!("wzi-narrowed-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    copy_tree(
        &Path::new(INTEROP).join("registry"),
        &parent.join("registry"),
    );
    let app = parent.join("narrowed");
    copy_tree(&Path::new(INTEROP).join("narrowed"), &app);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let port = listener.local_addr().unwrap().port().to_string();
    std::fs::write(app.join("data/port.txt"), &port).unwrap();
    let net = format!("net.connect:127.0.0.1:{port}");
    let mut args = vec!["run", "--audit", "audit.json"];
    if restricted {
        args.extend([
            "--allow",
            "io",
            "--allow",
            "fs.read:./data",
            "--allow",
            "fs.write:./data",
            "--allow",
            &net,
        ]);
    }
    let output = wzi(&app, &args);
    assert!(output.status.success(), "{}", text(&output));
    let mut received = Vec::new();
    while let Ok((mut stream, _)) = listener.accept() {
        stream.set_nonblocking(false).unwrap();
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).unwrap();
        received.push(bytes);
    }
    let audit = serde_json::from_slice(&std::fs::read(app.join("audit.json")).unwrap()).unwrap();
    let _ = std::fs::remove_dir_all(&parent);
    (
        String::from_utf8_lossy(&output.stdout).into_owned(),
        audit,
        received,
    )
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(Path::new(INTEROP).join("expected").join(name))
        .unwrap()
        .replace("\r\n", "\n")
}

fn enforcers(report: &serde_json::Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for event in report["events"].as_array().unwrap() {
        let line = format!(
            "{} {} {}",
            event["kind"].as_str().unwrap(),
            event["operation"].as_str().unwrap(),
            event["enforcer"].as_str().unwrap()
        );
        if !lines.contains(&line) {
            lines.push(line);
        }
    }
    lines.join("\n") + "\n"
}

#[test]
fn a_package_holds_only_the_narrowed_capabilities_it_was_handed_in_both_modes() {
    for (mode, restricted) in [("open", false), ("restricted", true)] {
        let (stdout, report, received) = narrowed(mode, restricted);
        assert_eq!(stdout, expected("narrowed.out"), "{mode}");
        assert_eq!(report["mode"], mode);
        assert_eq!(enforcers(&report), expected("narrowed.audit"), "{mode}");
        assert_eq!(
            received,
            [b"metrics\n".to_vec()],
            "{mode}: only the permitted push reached the listener"
        );
    }
}

#[test]
fn a_failure_at_any_host_operation_leaves_no_cleanup_of_the_narrowed_package_unfinished() {
    let parent = std::env::temp_dir().join(format!("wzi-narrowed-{}-sweep", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    copy_tree(
        &Path::new(INTEROP).join("registry"),
        &parent.join("registry"),
    );
    let app = parent.join("narrowed");
    copy_tree(&Path::new(INTEROP).join("narrowed"), &app);
    sweep(&app, 10);
    let _ = std::fs::remove_dir_all(&parent);
}
