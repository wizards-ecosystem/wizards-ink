//! The CLI, driven the way a person drives it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

mod support;

use support::{executable, text, wzi};

fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let made = wzi(&root, &["new", "app"]);
    assert!(made.status.success(), "{}", text(&made));
    root.join("app")
}

#[test]
fn a_scaffolded_project_says_hello_and_passes_its_test() {
    let root = project("hello");
    let ran = wzi(&root, &["run"]);
    assert!(ran.status.success(), "{}", text(&ran));
    assert_eq!(text(&ran), "Hello, Wizzy!\n");

    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", text(&tested));
    assert!(text(&tested).contains("1 passed"), "{}", text(&tested));
    for args in [&["check"][..], &["fmt", "--check"][..]] {
        let output = wzi(&root, args);
        assert!(output.status.success(), "{}", text(&output));
    }

    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() uses io {\n    print(\"Hello, Wizzy!\")   \n}\n",
    )
    .expect("write");
    let unformatted = wzi(&root, &["fmt", "--check"]);
    assert!(!unformatted.status.success());
    assert!(
        String::from_utf8_lossy(&unformatted.stdout).contains(
            "@@ -2 +2 @@\n-    print(\"Hello, Wizzy!\")   \n+    print(\"Hello, Wizzy!\")\n"
        ),
        "{}",
        text(&unformatted)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn coverage_runs_bounded_bodies_that_no_type_specialised() {
    let program = Path::new(env!("CARGO_MANIFEST_DIR")).join(
        "../wizc/tests/programs/core/a_bounded_body_keeps_its_dictionaries_apart_from_its_locals.wzi",
    );
    let tested = wzi(
        program.parent().expect("a directory"),
        &[
            "test",
            "--coverage",
            program.to_str().expect("a UTF-8 path"),
        ],
    );
    assert!(tested.status.success(), "{}", text(&tested));
    assert!(text(&tested).contains("1 passed"), "{}", text(&tested));
}

#[test]
fn memory_report_includes_unused_types_and_lists_filled_after_creation() {
    let root = project("memory-layouts");
    let source = "\
struct Point {
    x: Int
    y: Int
}

struct Empty {}

enum Marker {
    Empty,
    At(Int)
}

enum Uninhabited {}

fn main() {
    var samples: List<Int128> = []
    samples.push(18446744073709551619)
    let initial: List<Int128> = [18446744073709551619]
    var constructed = List<Bool>()
    constructed.push(true)
    assert samples == initial && constructed == [true]
}
";
    write_main(&root, source);

    let json = wzi(&root, &["explain-memory", "--json"]);
    assert!(json.status.success(), "{}", text(&json));
    let report: serde_json::Value = serde_json::from_slice(&json.stdout).expect("memory report");
    let declarations = report["declarations"].as_array().unwrap();
    let functions = report["functions"].as_array().unwrap();
    let plain = wzi(&root, &["explain-memory"]);
    assert!(plain.status.success(), "{}", text(&plain));
    let rendered = text(&plain);
    for name in ["Point", "Empty", "Marker.Empty", "Marker.At", "Uninhabited"] {
        let row = declarations
            .iter()
            .find(|row| row["declaration"] == name)
            .unwrap_or_else(|| panic!("missing layout for {name}"));
        let start = row["at"]["span"]["start"].as_u64().unwrap() as usize;
        let end = row["at"]["span"]["end"].as_u64().unwrap() as usize;
        assert_eq!(&source[start..end], name.rsplit('.').next().unwrap());
        assert!(rendered.contains(name), "{rendered}");
    }
    let layout_of = |name| {
        declarations
            .iter()
            .find(|row| row["declaration"] == name)
            .unwrap()["layout"]
            .as_str()
            .unwrap()
    };
    assert!(layout_of("Point").contains("VM: one block, a 24-byte header"));
    assert!(layout_of("Point").contains("native: one typed block with a 16-byte header"));
    assert!(layout_of("Empty").contains("native: one 16-byte block"));
    assert!(layout_of("Marker.Empty").contains("VM and native: no guest allocation"));
    let main = functions
        .iter()
        .find(|row| row["function"] == "main")
        .unwrap();
    let decisions = main["decisions"].as_array().unwrap();
    for place in ["[]", "[18446744073709551619]"] {
        let layout = decisions
            .iter()
            .find(|decision| decision["place"] == place)
            .and_then(|decision| decision["layout"].as_str())
            .unwrap_or_else(|| panic!("missing layout for {place}"));
        assert!(
            layout.contains("Int128") && layout.contains("16 bytes"),
            "{layout}"
        );
        assert!(rendered.contains(layout), "{rendered}");
    }
    let constructor = decisions
        .iter()
        .find(|decision| decision["place"] == "List<Bool>()")
        .and_then(|decision| decision["layout"].as_str())
        .expect("a typed list constructor reports its empty layout");
    assert!(
        constructor.contains("flat when populated with Bool") && rendered.contains(constructor),
        "{constructor}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_query_uses_diagnostic_positions_and_keeps_ranked_fits_in_brief_answers() {
    let root = project("query");
    let graph = |source: &str| {
        std::fs::write(root.join("src/main.wzi"), source).unwrap();
        let output = wzi(&root, &["query", "graphHash", "--file", "src/main.wzi"]);
        assert!(output.status.success(), "{}", text(&output));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).unwrap()
    };
    let first = graph("fn main() {}\n");
    assert_eq!(first["scheme"], "graph-1");
    assert_eq!(first, graph("fn  main() { }\n"));
    assert_ne!(first, graph("fn main() { let _ = 1 }\n"));
    write_main(&root, "fn main() {\n    let _: Int = ???\n}\n");
    let ask = |question, column, flags: &[&str]| {
        let mut args = vec![
            "query",
            question,
            "--file",
            "src/main.wzi",
            "--line",
            "2",
            "--column",
            column,
        ];
        args.extend_from_slice(flags);
        let output = wzi(&root, &args);
        assert!(output.status.success(), "{}", text(&output));
        serde_json::from_slice::<serde_json::Value>(&output.stdout).expect("one answer")
    };
    assert_eq!(ask("expectedType", "18", &[])["expected_type"], "Int");
    let mut full = ask("fits", "18", &[]);
    assert!(full.as_object_mut().unwrap().remove("in_scope").is_some());
    assert_eq!(ask("fits", "18", &["--brief"]), full);
    let holes = wzi(
        &root,
        &["query", "holes", "--file", "src/main.wzi", "--brief"],
    );
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&holes.stdout).unwrap(),
        serde_json::json!([full])
    );
    for flags in [
        &[
            "query",
            "fits",
            "--file",
            "src/main.wzi",
            "--line",
            "0",
            "--column",
            "1",
        ][..],
        &["query", "symbols", "--brief"],
        &["skill", "show", "missing.md"],
    ] {
        assert!(!wzi(&root, flags).status.success(), "{flags:?}");
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_reader_that_stops_reading_ends_the_command_quietly() {
    let root = project("closed-pipe");
    let mut page = String::new();
    for index in 0..1000 {
        write!(
            page,
            "/// Returns {index}.\npub fn f{index}() -> Int {{\n    {index}\n}}\n\n"
        )
        .expect("a String takes any text");
    }
    page.push_str("fn main() uses io {\n    for line in 0..5000 {\n        print(\"line {line} of what the program prints\")\n    }\n}\n");
    write_main(&root, &page);
    for args in [&["doc", "src/main.wzi"][..], &["run"][..]] {
        let mut child = std::process::Command::new(executable())
            .current_dir(&root)
            .args(args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("the toolchain runs");
        drop(child.stdout.take());
        let ended = child.wait_with_output().expect("the toolchain ends");
        assert_eq!(ended.status.code(), Some(141), "{args:?}: {}", text(&ended));
        assert!(ended.stderr.is_empty(), "{args:?}: {}", text(&ended));
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn an_error_main_returns_is_one_line_on_stderr() {
    let root = project("entry-error");
    write_main(
        &root,
        "fn main() -> Result<(), String> {\n    Err(\"no config\")\n}\n",
    );
    let ran = wzi(&root, &["run"]);
    assert_eq!(ran.status.code(), Some(1));
    assert_eq!(String::from_utf8_lossy(&ran.stderr), "no config\n");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_test_block_cannot_do_what_it_was_not_allowed() {
    let root = project("test-authority");
    write_main(
        &root,
        "import std.io\n\nfn main() {\n}\n\ntest \"touches the terminal\" {\n    print(\"touched\")\n    assert !io.is_terminal(io.Stream.Output)\n}\n\ntest \"pure\" {\n    assert 1 + 1 == 2\n}\n",
    );

    // A test's output is captured, so it is never a terminal, whatever launched `wzi test`.
    for grant in [vec!["--allow", "io"], vec![]] {
        let mut args = vec!["test"];
        args.extend(grant.iter().copied());
        let output = wzi(&root, &args);
        assert!(output.status.success(), "{:?}: {}", args, text(&output));
        assert!(
            text(&output).contains("test touches the terminal ... ok"),
            "{}",
            text(&output)
        );
    }

    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["test"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?} was allowed");
        assert!(!text(&output).contains("touched"), "{}", text(&output));
        assert!(!text(&output).contains("passed"), "{}", text(&output));
        assert!(
            text(&output).contains("these tests use io, which you did not allow"),
            "{}",
            text(&output)
        );
    }

    // Only the tests about to run count: the pure one runs under nothing.
    let output = wzi(&root, &["test", "--deny-all", "--filter", "pure"]);
    assert!(output.status.success(), "{}", text(&output));
    assert!(text(&output).contains("1 passed"), "{}", text(&output));

    let output = wzi(&root, &["test", "--deny-all", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", text(&output)));
    assert_eq!(answer["error"]["code"], "authority-withheld", "{answer}");

    let output = wzi(&root, &["test", "--allow", "nonsense"]);
    assert_eq!(output.status.code(), Some(1), "{}", text(&output));
    assert!(text(&output).contains("nonsense"), "{}", text(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn simulated_schedules_replay_and_name_the_failing_seed() {
    let root = project("schedules");
    write_main(
        &root,
        "fn square(value: Int) -> Int { value * value }\nfn pair() -> List<Int> {\n    scope {\n        let first = spawn square(3)\n        let second = spawn square(4)\n        [first.join(), second.join()]\n    }\n}\nfn main() {}\ntest \"passes\" { assert pair() == [9, 16] }\ntest \"fails\" { assert pair() == [16, 9] }\n",
    );
    std::fs::write(root.join("world.json"), "{}").expect("simulation world");
    let checked = wzi(
        &root,
        &[
            "test",
            "--deny-all",
            "--filter",
            "passes",
            "--schedules",
            "2",
            "--seed",
            "17",
            "--simulation",
            "world.json",
            "--json",
        ],
    );
    assert!(checked.status.success(), "{}", text(&checked));
    let rows: serde_json::Value = serde_json::from_slice(&checked.stdout).expect("JSON results");
    assert_eq!(rows.as_array().expect("rows").len(), 4);
    assert_eq!(rows[1]["schedule"], "PCT");
    assert_eq!(rows[1]["seed"], 17);
    assert_eq!(rows[3]["seed"], 18);
    assert!(
        rows.as_array()
            .expect("rows")
            .iter()
            .all(|row| row["passed"] == true)
    );

    let failed = wzi(
        &root,
        &[
            "test",
            "--deny-all",
            "--filter",
            "fails",
            "--schedules",
            "2",
            "--seed",
            "17",
            "--json",
        ],
    );
    assert_eq!(failed.status.code(), Some(1), "{}", text(&failed));
    let failures: serde_json::Value =
        serde_json::from_slice(&failed.stdout).expect("JSON failures");
    assert_eq!(failures[3]["seed"], 18);
    assert_eq!(failures[3]["passed"], false);

    let replayed = wzi(
        &root,
        &[
            "test",
            "--deny-all",
            "--filter",
            "fails",
            "--schedules",
            "1",
            "--seed",
            "18",
            "--json",
        ],
    );
    assert_eq!(replayed.status.code(), Some(1), "{}", text(&replayed));
    let repeated: serde_json::Value =
        serde_json::from_slice(&replayed.stdout).expect("JSON replay");
    assert_eq!(repeated[1]["report"], failures[3]["report"]);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

fn repl(args: &[&str], input: &str) -> std::process::Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = std::process::Command::new(executable())
        .arg("repl")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the repl starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(input.as_bytes())
        .expect("write");
    child.wait_with_output().expect("the repl ends")
}

#[test]
fn a_retained_local_keeps_its_type() {
    let output = repl(
        &[],
        "let n = sum\nfn sum(xs: List<Int>) -> String {\n    \"mine\"\n}\nprint(\"after\")\nprint(\"{n([1, 2])}\")\n:q\n",
    );
    assert!(output.status.success(), "{}", text(&output));
    let answer = String::from_utf8_lossy(&output.stdout);
    let (_, answer) = answer.split_once('\n').expect("the banner");
    assert_eq!(
        answer,
        "> > ... ... error: a retained local's type changed\n> after\n> 3\n> "
    );
}

#[test]
fn a_retained_value_names_what_it_did() {
    let output = repl(
        &[],
        "let say = print\nlet m = abs(-3)\nsay(\"hi\")\nimport std.json\nfn show<T: Show + Transfer>(x: T) -> fn() -> String { fn() { \"{x}\" } }\nlet f = show(json.Value.Null)\nenum Color {\n    Red\n    Blue\n}\nprint(f())\n:q\n",
    );
    assert!(output.status.success(), "{}", text(&output));
    let answer = String::from_utf8_lossy(&output.stdout);
    let (_, answer) = answer.split_once('\n').expect("the banner");
    assert_eq!(answer, "> > > hi\n> > > > ... ... ... > Null\n> ");
}

#[test]
fn a_session_cannot_do_what_it_was_not_allowed() {
    let session = |args: &[&str]| {
        let output = repl(args, "let x = 1 + 1\nprint(\"{x}\")\n");
        (output.status, text(&output))
    };
    let (status, text) = session(&["--deny-all"]);
    assert!(status.success(), "{text}");
    assert!(text.contains("uses io"), "{text}");
    assert!(text.contains("--allow io"), "{text}");
    assert!(!text.contains("> 2\n"), "{text}");

    let (status, text) = session(&["--allow", "io"]);
    assert!(status.success(), "{text}");
    assert!(text.contains("> 2\n"), "{text}");

    let (status, text) = session(&["--allow", "nonsense"]);
    assert!(!status.success(), "{text}");
    assert!(text.contains("nonsense"), "{text}");
}

#[test]
fn a_fix_commits_every_file() {
    let root = project("fix-commit");
    let main = root.join("src/main.wzi");
    let test = root.join("tests/main_test.wzi");
    std::fs::write(&main, "fn main() uses io {\n    print(\"hi\");\n}\n").unwrap();
    std::fs::write(&test, "test \"adds\" {\n    assert 1 + 1 == 2;\n}\n").unwrap();
    let listing = |dir: &str| {
        let mut names: Vec<_> = std::fs::read_dir(root.join(dir))
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        names.sort();
        names
    };
    let listed = [listing("src"), listing("tests")];

    let fixed = wzi(&root, &["fix"]);
    assert!(fixed.status.success(), "{}", text(&fixed));
    assert_eq!(
        std::fs::read_to_string(&main).unwrap(),
        "fn main() uses io {\n    print(\"hi\")\n}\n"
    );
    assert_eq!(
        std::fs::read_to_string(&test).unwrap(),
        "test \"adds\" {\n    assert 1 + 1 == 2\n}\n"
    );
    assert_eq!([listing("src"), listing("tests")], listed);
    let checked = wzi(&root, &["check", "--deny-warnings"]);
    assert!(checked.status.success(), "{}", text(&checked));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

// A program written over the scaffold's main replaces the scaffold's test of it too.
fn write_main(root: &Path, source: &str) {
    std::fs::write(root.join("src/main.wzi"), source).unwrap();
    std::fs::remove_file(root.join("tests/main_test.wzi")).unwrap();
}

#[test]
fn generated_items_hash_their_foreign_declaration() {
    let root = project("foreign-hash");
    let hash = |artifact: &str| {
        let source = format!(
            r#"pub component tally from "{artifact}" {{
    world "wizzy:example/tally"
    fn total(n: Int32) -> Int32
}}
fn main() {{}}
"#
        );
        std::fs::write(root.join("src/main.wzi"), source).unwrap();
        let output = wzi(&root, &["interface", "src/main.wzi", "--json"]);
        assert!(output.status.success(), "{}", text(&output));
        let surface: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let items = surface["items"].as_array().unwrap();
        let item = |name: &str| items.iter().find(|item| item["name"] == name).unwrap();
        let instance = item("TallyInstance");
        assert_eq!(instance["kind"], "opaque resource");
        assert_eq!(instance["def_hash"], item("total")["def_hash"]);
        instance["def_hash"].clone()
    };
    assert_ne!(hash("tally.wasm"), hash("replacement.wasm"));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn projected_writes_are_not_fip() {
    let root = project("projected-write-fip");
    write_main(
        &root,
        "pub struct Box { value: Int }

pub fn list_write(xs: List<Int>) -> List<Int> {
    var out = xs
    out[0] = 9
    out
}

pub fn field_write(box: Box) -> Box {
    var out = box
    out.value = 9
    out
}

pub fn scalar_write(x: Int) -> Int {
    var out = x
    out = 9
    out
}

fn main() {}
",
    );
    let output = wzi(&root, &["interface"]);
    assert!(output.status.success(), "{}", text(&output));
    let shown = text(&output);
    for (name, badge) in [
        ("list_write", "; not fip;"),
        ("field_write", "; not fip;"),
        ("scalar_write", "; fip;"),
    ] {
        let line = shown
            .lines()
            .find(|line| line.contains(&format!("fn {name}(")))
            .unwrap();
        assert!(line.contains(badge), "{line}");
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

const MINTS: &str = "import std.secrets\n\nfn main() uses io, secrets {\n    let token = secrets.token(32)\n    print(\"minted {token}\")\n    print(secrets.expose(token).unwrap())\n}\n";

#[test]
fn the_manifest_lists_secrets_apart_from_random() {
    let root = project("secret-manifest");
    write_main(
        &root,
        "import std.random\nimport std.secrets\n\npub fn roll() -> Int uses random {\n    random.int(1, 6)\n}\n\npub fn mint() -> Secret uses secrets {\n    secrets.token(8)\n}\n\nfn main() uses io, random, secrets {\n    let _ = mint()\n    print(\"{roll()}\")\n}\n",
    );
    let output = wzi(&root, &["capabilities", "--json"]);
    assert!(output.status.success(), "{}", text(&output));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let rows = value["package"]["declarations"].as_array().unwrap();
    let effects = |name: &str| {
        let row = rows.iter().find(|row| row["name"] == name).unwrap();
        row["callable"]["inferred"].clone()
    };
    assert_eq!(effects("roll"), serde_json::json!(["random"]));
    assert_eq!(effects("mint"), serde_json::json!(["secrets"]));
    let inferred: Vec<_> = value["package"]["inferred"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| row["effect"].as_str().unwrap().to_owned())
        .collect();
    assert!(inferred.contains(&"secrets".to_owned()) && inferred.contains(&"random".to_owned()));
}

#[test]
fn observations_of_a_run_that_drew_secrets_are_readable_by_their_owner_only() {
    let root = project("secret-observations");
    write_main(&root, MINTS);
    let output = wzi(&root, &["run", "--observations", "obs"]);
    assert!(output.status.success(), "{}", text(&output));
    let token = String::from_utf8_lossy(&output.stdout)
        .lines()
        .nth(1)
        .unwrap()
        .to_owned();
    for name in ["observations.json", "summary.txt"] {
        let path = root.join("obs").join(name);
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains(&token), "{name} holds the token");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o077, 0, "{name} is {mode:o}");
        }
    }
    assert!(
        std::fs::read_to_string(root.join("obs/observations.json"))
            .unwrap()
            .contains("secretBytes")
    );
}

const CAPABILITIES: &str = include_str!("../../../examples/v0.3/capabilities.wzi");

fn scratch(name: &str, files: &[(&str, &str)]) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("wizzy-audit-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp");
    for (file, text) in files {
        std::fs::write(dir.join(file), text).expect("write");
    }
    dir
}

fn audit_report(dir: &Path) -> serde_json::Value {
    let text = std::fs::read_to_string(dir.join("audit.json")).expect("the audit was written");
    serde_json::from_str(&text).expect("the audit is JSON")
}

fn kinds(report: &serde_json::Value) -> std::collections::BTreeSet<&str> {
    report["events"]
        .as_array()
        .expect("events")
        .iter()
        .map(|event| event["kind"].as_str().expect("kind"))
        .collect()
}

fn assert_complete(report: &serde_json::Value) {
    let events = report["events"].as_array().expect("events");
    assert!(!events.is_empty(), "{report}");
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["index"], index, "{event}");
        for field in ["effect", "operation", "module", "boundary", "enforcer"] {
            assert!(event[field].is_string(), "{field} is missing from {event}");
        }
    }
    assert_eq!(report["summary"]["events"], events.len());
    assert!(report["static"]["program"].is_object());
}

#[test]
fn an_audit_records_each_admission_with_its_enforcer_and_matches_the_manifest() {
    let dir = scratch("kinds", &[("capabilities.wzi", CAPABILITIES)]);
    let plain = wzi(&dir, &["run", "capabilities.wzi"]);
    let audited = wzi(&dir, &["run", "capabilities.wzi", "--audit", "audit.json"]);
    assert!(plain.status.success(), "{}", text(&plain));
    assert_eq!(plain.status.code(), audited.status.code());
    assert_eq!(plain.stdout, audited.stdout);

    let report = audit_report(&dir);
    assert_complete(&report);
    assert_eq!(report["mode"], "open");
    assert_eq!(
        kinds(&report),
        [
            "attenuated",
            "delegated",
            "denied",
            "exercised",
            "minted",
            "received",
            "revoked"
        ]
        .into()
    );
    let events = report["events"].as_array().expect("events");
    assert!(events.iter().any(|event| event["boundary"] == "task"));
    assert!(
        events
            .iter()
            .any(|event| event["kind"] == "denied" && event["enforcer"] == "host-enforcement")
    );

    let manifest = wzi(&dir, &["capabilities", "capabilities.wzi", "--json"]);
    let manifest: serde_json::Value = serde_json::from_slice(&manifest.stdout).expect("JSON");
    assert_eq!(report["static"], manifest);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_restricted_audit_names_its_root_and_changes_no_outcome() {
    let dir = scratch("restricted", &[("capabilities.wzi", CAPABILITIES)]);
    let flags = [
        "--allow",
        "io",
        "--allow",
        "fs.read:.",
        "--allow",
        "fs.write:.",
    ];
    let mut plain = vec!["run", "capabilities.wzi"];
    plain.extend(flags);
    let mut audited = plain.clone();
    audited.extend(["--audit", "audit.json"]);
    let plain = wzi(&dir, &plain);
    let audited = wzi(&dir, &audited);
    assert!(plain.status.success(), "{}", text(&plain));
    assert_eq!(plain.status.code(), audited.status.code());
    assert_eq!(plain.stdout, audited.stdout);

    let report = audit_report(&dir);
    assert_complete(&report);
    assert_eq!(report["mode"], "restricted");
    let root = report["root"].as_array().expect("root");
    assert!(root.contains(&serde_json::json!({ "effect": "fs.read", "target": "." })));
    assert!(root.contains(&serde_json::json!({ "effect": "io" })));
    let _ = std::fs::remove_dir_all(&dir);
}

fn tree(dir: &Path) -> std::collections::BTreeMap<String, Vec<u8>> {
    fn walk(dir: &Path, prefix: &str, files: &mut std::collections::BTreeMap<String, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).expect("read") {
            let entry = entry.expect("entry");
            let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
            if entry.file_type().expect("type").is_dir() {
                walk(&entry.path(), &format!("{name}/"), files);
            } else {
                files.insert(name, std::fs::read(entry.path()).expect("read"));
            }
        }
    }
    let mut files = std::collections::BTreeMap::new();
    walk(dir, "", &mut files);
    files
}

#[test]
fn a_second_skill_install_changes_nothing_and_a_changed_file_needs_force() {
    let root = scratch("skill-again", &[]);
    std::fs::create_dir(root.join(".claude")).expect("agent directory");
    let first = wzi(&root, &["skill", "install"]);
    assert!(first.status.success(), "{}", text(&first));
    let skill = root.join(".claude/skills/wizzy-language");
    let written = tree(&skill);

    let again = wzi(&root, &["skill", "install"]);
    assert!(again.status.success(), "{}", text(&again));
    assert!(
        text(&again).ends_with("is up to date\n"),
        "{}",
        text(&again)
    );
    assert_eq!(tree(&skill), written);

    std::fs::write(skill.join("SKILL.md"), "mine\n").expect("edit");
    let refused = wzi(&root, &["skill", "install"]);
    assert!(!refused.status.success(), "{}", text(&refused));
    assert_eq!(
        std::fs::read(skill.join("SKILL.md")).expect("read"),
        b"mine\n"
    );
    let forced = wzi(&root, &["skill", "install", "--force"]);
    assert!(forced.status.success(), "{}", text(&forced));
    assert_eq!(tree(&skill), written);
    let _ = std::fs::remove_dir_all(&root);
}

#[cfg(unix)]
#[test]
fn a_program_reduces_to_the_lines_that_keep_its_diagnostic() {
    let program = "// A report with one missing effect.\nstruct Point {\n    x: Int\n    y: Int\n}\n\nfn add(a: Int, b: Int) -> Int {\n    a + b\n}\n\nfn show(p: Point) {\n    let total = add(p.x, p.y)\n    print(\"total {total}\")\n}\n\nfn main() uses io {\n    let p = Point(x: 1, y: 2)\n    show(p)\n    print(\"done\")\n}\n";
    let root = scratch("reduce", &[("bug.wzi", program)]);
    let still = format!(
        "{} check \"$1\" | grep -q missing-effect",
        executable().display()
    );
    let reduced = wzi(
        &root,
        &["reduce", "bug.wzi", "--", "sh", "-c", &still, "sh", "{}"],
    );
    assert!(reduced.status.success(), "{}", text(&reduced));
    assert_eq!(
        std::fs::read_to_string(root.join("bug_reduced.wzi")).expect("the result is written"),
        "fn show() {\n    print(\"\")\n}\n",
        "{}",
        text(&reduced)
    );
    assert_eq!(
        std::fs::read_to_string(root.join("bug.wzi")).expect("the input stays"),
        program
    );
    let _ = std::fs::remove_dir_all(&root);
}
