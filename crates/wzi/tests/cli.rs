//! The CLI, driven the way a person drives it.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const PROJECT_COMMANDS: &[&[&str]] = &[
    &["check"],
    &["check", "--json"],
    &["check", "--format", "sarif"],
    &["run"],
    &["build", "--output", "program.wzb"],
    &["test"],
    &["test", "--json"],
    &["effects"],
    &["effects", "--json"],
    &["capabilities"],
    &["capabilities", "--json"],
    &["doc"],
    &["doc", "--json"],
    &["explain-memory"],
    &["explain-memory", "--json"],
    &["fix", "--check"],
    &["fmt", "--check"],
];

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn combined_output(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn assert_no_build_stage(path: &Path) {
    assert!(std::fs::read_dir(path).expect("directory").all(|entry| {
        let name = entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .into_owned();
        !name.starts_with(".wzi-output-") && !name.starts_with(".wizbuild-")
    }));
}

fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let made = wzi(&root, &["new", "app"]);
    assert!(made.status.success(), "{}", combined_output(&made));
    root.join("app")
}

fn transition_args_at_line(line: &str) -> [&str; 11] {
    [
        "authority-transition",
        "before.wzi",
        "after.wzi",
        "--before-line",
        line,
        "--before-column",
        "8",
        "--after-line",
        line,
        "--after-column",
        "8",
    ]
}

#[test]
fn authority_transition_uses_one_based_declaration_coordinates_without_writing_sources() {
    let root =
        std::env::temp_dir().join(format!("wizzy-authority-transition-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let before = "pub fn answer() -> Int { 1 }\n";
    let after = "pub fn answer() -> Int { 2 }\n";
    std::fs::write(root.join("before.wzi"), before).unwrap();
    std::fs::write(root.join("after.wzi"), after).unwrap();
    let args = transition_args_at_line("1");
    let output = wzi(&root, &args);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(combined_output(&output).contains("Assessment: NoChange"));
    assert!(combined_output(&output).contains("public authority-bound compatibility: compatible"));
    let mut json_args = args.to_vec();
    json_args.push("--json");
    let output = wzi(&root, &json_args);
    assert!(output.status.success(), "{}", combined_output(&output));
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["overall"], "noChange");
    assert_eq!(value["source_pair"]["replacement"], after);
    assert_eq!(
        value["before"]["declaration"]["declared_at"]["start"]["column"],
        7
    );
    assert_eq!(
        std::fs::read_to_string(root.join("before.wzi")).unwrap(),
        before
    );
    assert_eq!(
        std::fs::read_to_string(root.join("after.wzi")).unwrap(),
        after
    );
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
    let root = std::env::temp_dir().join(format!(
        "wizzy-authority-transitions-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    for (before, after, text, overall, compatibility, exercise, ceiling) in [
        (
            BEFORE,
            GROWTH,
            "Assessment: Audit; public authority-bound compatibility: compatible\n\
             Inferred authority exercise: Increased; effective authority bound: Unchanged",
            "audit",
            "compatible",
            "increased",
            "unchanged",
        ),
        (
            GROWTH,
            BEFORE,
            "Assessment: Changed; public authority-bound compatibility: compatible\n\
             Inferred authority exercise: Decreased; effective authority bound: Unchanged",
            "changed",
            "compatible",
            "decreased",
            "unchanged",
        ),
        (
            BEFORE,
            CEILING,
            "Assessment: Changed; public authority-bound compatibility: clause-breaking{effect}\n\
             Inferred authority exercise: Unchanged; effective authority bound: Widened",
            "changed",
            "clause-breaking{effect}",
            "unchanged",
            "widened",
        ),
    ] {
        std::fs::write(root.join("before.wzi"), before).unwrap();
        std::fs::write(root.join("after.wzi"), after).unwrap();
        let args = transition_args_at_line("3");
        let output = wzi(&root, &args);
        assert!(output.status.success(), "{}", combined_output(&output));
        assert!(
            combined_output(&output).contains(text),
            "{}",
            combined_output(&output)
        );
        let mut json_args = args.to_vec();
        json_args.push("--json");
        let output = wzi(&root, &json_args);
        assert!(output.status.success(), "{}", combined_output(&output));
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(value["assessed"], true);
        assert_eq!(value["overall"], overall);
        assert_eq!(value["public_compatibility"], compatibility);
        assert_eq!(value["exercise"]["change"], exercise);
        assert_eq!(value["ceiling"]["change"], ceiling);
        for (dir, source) in [("base", before), ("head", after)] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("main.wzi"), source).unwrap();
        }
        let diff = wzi(
            &root,
            &["interface-diff", "base/main.wzi", "head/main.wzi", "--json"],
        );
        assert!(diff.status.success(), "{}", combined_output(&diff));
        let diff: serde_json::Value = serde_json::from_slice(&diff.stdout).unwrap();
        assert_eq!(diff["verdict"], value["public_compatibility"]);
        assert_eq!(
            std::fs::read_to_string(root.join("before.wzi")).unwrap(),
            before
        );
    }
}

#[test]
fn interface_commands_print_the_queries_and_refuse_a_program_that_does_not_check() {
    let root = std::env::temp_dir().join(format!("wizzy-interface-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    let before = "pub fn answer() -> Int {
    1
}
";
    let after = "pub fn answer() -> Int {
    1
}

pub fn extra() -> Int {
    2
}
";
    for (dir, source) in [("base", before), ("head", after)] {
        std::fs::create_dir_all(root.join(dir)).unwrap();
        std::fs::write(root.join(dir).join("main.wzi"), source).unwrap();
    }
    let json = |args: &[&str]| -> serde_json::Value {
        let output = wzi(&root, args);
        assert!(output.status.success(), "{}", combined_output(&output));
        serde_json::from_slice(&output.stdout).unwrap()
    };
    let interface = json(&["interface", "head/main.wzi", "--json"]);
    let items = interface["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0]["name"], "answer");
    assert_eq!(items[0]["fip"], true);
    assert_eq!(items[0]["def_hash"]["scheme"], "fmt-1");
    let hashes = json(&["def-hash", "head/main.wzi", "--json"]);
    assert_eq!(hashes[0]["def_hash"], items[0]["def_hash"]);
    let certificate = json(&[
        "diff-certificate",
        "base/main.wzi",
        "head/main.wzi",
        "--json",
    ]);
    assert_eq!(
        certificate["sentence"],
        "this diff cannot perform effects outside {}, and no public signature changed"
    );
    let human = wzi(&root, &["interface-diff", "base/main.wzi", "head/main.wzi"]);
    assert!(combined_output(&human).starts_with("verdict: additive"));

    std::fs::create_dir_all(root.join("broken")).unwrap();
    std::fs::write(
        root.join("broken/main.wzi"),
        "pub fn answer() -> Int {
    1 +
}
",
    )
    .unwrap();
    let failed = wzi(
        &root,
        &[
            "interface-diff",
            "base/main.wzi",
            "broken/main.wzi",
            "--json",
        ],
    );
    assert!(!failed.status.success());
    let failure: serde_json::Value = serde_json::from_slice(&failed.stdout).unwrap();
    assert_eq!(failure["error"]["code"], "invalid-interface");
    let missing = wzi(&root, &["interface", "absent.wzi", "--json"]);
    assert!(!missing.status.success());
    assert!(String::from_utf8_lossy(&missing.stdout).contains("\"error\""));
}

#[test]
fn capabilities_reports_callable_declarations_without_widening_entry_authority() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi");
    let root = fixture.parent().unwrap();
    let file = fixture.file_name().unwrap().to_str().unwrap();
    let output = wzi(root, &["capabilities", file, "--json"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(output.stderr.is_empty());
    let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["program"]["inferred"], serde_json::json!([]));
    assert_eq!(value["package"]["inferred"][0]["effect"], "io");
    let rows = value["package"]["declarations"].as_array().unwrap();
    let answer = rows.iter().find(|row| row["name"] == "answer").unwrap();
    assert_eq!(answer["callable"]["inferred"], serde_json::json!([]));
    assert_eq!(answer["callable"]["declared"], serde_json::json!(["io"]));
    assert_eq!(answer["callable"]["reserved"], serde_json::json!(["io"]));
    let prelude = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../wizc/src/prelude.wzi"),
    )
    .unwrap();
    assert_eq!(
        rows.iter()
            .filter(|row| row["declared_at"]["file"] == "<prelude>")
            .count(),
        prelude
            .lines()
            .filter(|line| line.starts_with("pub fn "))
            .count()
    );
    assert_eq!(rows.iter().filter(|row| row["name"] == "choose").count(), 2);
    assert_eq!(value["tests"]["declarations"].as_array().unwrap().len(), 2);
    let output = wzi(root, &["capabilities", file]);
    assert!(output.status.success(), "{}", combined_output(&output));
    for text in [
        "Reserved headroom: io",
        "Cleanup forwards: T",
        "where pending cancellation is also delivered",
        "does not bound synchronous host-callback duration",
    ] {
        assert!(
            combined_output(&output).contains(text),
            "{}",
            combined_output(&output)
        );
    }
    let output = wzi(root, &["run", file, "--deny-all"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

#[test]
fn every_project_command_succeeds_inside_a_project() {
    let root = project("inside");
    for args in PROJECT_COMMANDS {
        let output = wzi(&root, args);
        assert!(
            output.status.success(),
            "`wzi {}` failed:\n{}",
            args.join(" "),
            combined_output(&output)
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn every_project_command_takes_the_project_as_an_argument() {
    let root = project("argument");
    let here = root.parent().expect("parent").to_path_buf();
    for args in PROJECT_COMMANDS {
        let mut with_path: Vec<&str> = args.to_vec();
        with_path.push("app");
        let output = wzi(&here, &with_path);
        assert!(
            output.status.success(),
            "`wzi {}` failed:\n{}",
            with_path.join(" "),
            combined_output(&output)
        );
    }
    let _ = std::fs::remove_dir_all(&here);
}

#[test]
fn a_scaffolded_project_says_hello_and_passes_its_test() {
    let root = project("hello");
    let agents = std::fs::read_to_string(root.join("AGENTS.md")).expect("agent instructions");
    assert!(agents.contains("wzi check --deny-warnings"), "{agents}");
    assert!(agents.contains("wzi capabilities"), "{agents}");
    assert_eq!(
        std::fs::read_to_string(root.join("CLAUDE.md")).expect("Claude import"),
        "@AGENTS.md\n"
    );
    let ran = wzi(&root, &["run"]);
    assert!(ran.status.success(), "{}", combined_output(&ran));
    assert_eq!(combined_output(&ran), "Hello, Wizzy!\n");

    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", combined_output(&tested));
    assert!(
        combined_output(&tested).contains("1 passed"),
        "{}",
        combined_output(&tested)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn documentation_output_replaces_one_complete_regular_file() {
    let root = project("doc-output");
    let page = root.join("page.html");
    std::fs::write(&page, "incomplete").expect("old page");

    let output = wzi(&root, &["doc", "--out", "page.html"]);

    assert!(output.status.success(), "{}", combined_output(&output));
    let html = std::fs::read_to_string(&page).expect("page");
    assert!(html.contains("<html"), "{html}");
    assert!(!html.contains("incomplete"), "{html}");
    assert!(std::fs::read_dir(&root).expect("project").all(|entry| {
        !entry
            .expect("entry")
            .file_name()
            .to_string_lossy()
            .starts_with(".wzi-output-")
    }));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn documentation_output_never_writes_through_a_symbolic_link() {
    use std::os::unix::fs::symlink;

    let root = project("doc-link");
    let target = root.join("target.html");
    let page = root.join("page.html");
    std::fs::write(&target, "keep me").expect("target");
    symlink(&target, &page).expect("page link");

    let output = wzi(&root, &["doc", "--out", "page.html"]);

    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert_eq!(std::fs::read_to_string(&target).expect("target"), "keep me");
    assert!(
        std::fs::symlink_metadata(&page)
            .expect("page link")
            .file_type()
            .is_symlink()
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn build_emits_a_valid_new_artifact_and_never_replaces_it() {
    let root = project("build");
    let artifact = root.join("hello.wzb");
    let path = artifact.to_str().expect("temporary path is UTF-8");
    let built = wzi(&root, &["build", "--output", path]);
    assert!(built.status.success(), "{}", combined_output(&built));
    let bytes = std::fs::read(&artifact).expect("artifact");
    assert!(wizrt::decode(&bytes).is_ok());

    let repeated = wzi(&root, &["build", "--output", path]);
    assert_eq!(
        repeated.status.code(),
        Some(1),
        "{}",
        combined_output(&repeated)
    );
    assert_eq!(std::fs::read(&artifact).expect("artifact"), bytes);
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn build_never_replaces_an_existing_hard_link_or_directory() {
    let root = project("build-aliases");
    let precious = root.join("precious.txt");
    std::fs::write(&precious, "keep me").expect("sentinel");

    let hard_link = root.join("hard-link.wzb");
    std::fs::hard_link(&precious, &hard_link).expect("hard link");
    let refused = wzi(
        &root,
        &[
            "build",
            "--output",
            hard_link.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert_eq!(
        refused.status.code(),
        Some(1),
        "{}",
        combined_output(&refused)
    );
    assert_eq!(std::fs::read_to_string(&precious).unwrap(), "keep me");
    assert_eq!(std::fs::read_to_string(&hard_link).unwrap(), "keep me");

    let directory = root.join("directory.wzb");
    std::fs::create_dir(&directory).expect("sentinel directory");
    std::fs::write(directory.join("sentinel"), "keep me").expect("directory sentinel");
    let refused = wzi(
        &root,
        &[
            "build",
            "--output",
            directory.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert_eq!(
        refused.status.code(),
        Some(1),
        "{}",
        combined_output(&refused)
    );
    assert_eq!(
        std::fs::read_to_string(directory.join("sentinel")).unwrap(),
        "keep me"
    );
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn build_never_follows_an_existing_symbolic_link() {
    let root = project("build-symlink");
    let precious = root.join("precious.txt");
    let artifact = root.join("symbolic-link.wzb");
    std::fs::write(&precious, "keep me").expect("sentinel");
    std::os::unix::fs::symlink(&precious, &artifact).expect("symbolic link");

    let refused = wzi(
        &root,
        &[
            "build",
            "--output",
            artifact.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert_eq!(
        refused.status.code(),
        Some(1),
        "{}",
        combined_output(&refused)
    );
    assert!(
        std::fs::symlink_metadata(&artifact)
            .unwrap()
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&precious).unwrap(), "keep me");
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn racing_builds_publish_exactly_one_complete_artifact() {
    let root = project("build-race");
    let artifact = root.join("race.wzb");
    let path = artifact.to_str().expect("temporary path is UTF-8");
    let spawn = || {
        let mut command = Command::new(env!("CARGO_BIN_EXE_wzi"));
        command
            .current_dir(&root)
            .args(["build", "--output", path])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped());
        command.spawn().expect("build starts")
    };
    let first = spawn();
    let second = spawn();
    let first = first.wait_with_output().expect("first build exits");
    let second = second.wait_with_output().expect("second build exits");
    assert_eq!(
        usize::from(first.status.success()) + usize::from(second.status.success()),
        1,
        "first:\n{}\nsecond:\n{}",
        combined_output(&first),
        combined_output(&second)
    );
    let bytes = std::fs::read(&artifact).expect("published artifact");
    assert!(wizrt::decode(&bytes).is_ok());
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn independent_directories_produce_identical_artifact_bytes() {
    let first = project("build-reproducible-a");
    let second = project("build-reproducible-b");
    let first_artifact = first.join("program.wzb");
    let second_artifact = second.join("program.wzb");
    let first_build = wzi(
        &first,
        &[
            "build",
            "--output",
            first_artifact.to_str().expect("temporary path is UTF-8"),
        ],
    );
    let second_build = wzi(
        &second,
        &[
            "build",
            "--output",
            second_artifact.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert!(
        first_build.status.success(),
        "{}",
        combined_output(&first_build)
    );
    assert!(
        second_build.status.success(),
        "{}",
        combined_output(&second_build)
    );
    assert_eq!(
        std::fs::read(&first_artifact).unwrap(),
        std::fs::read(&second_artifact).unwrap()
    );
    let _ = std::fs::remove_dir_all(first.parent().expect("parent"));
    let _ = std::fs::remove_dir_all(second.parent().expect("parent"));
}

#[test]
fn staging_names_do_not_duplicate_a_long_output_filename() {
    let root = project("build-long-name");
    let artifact = root.join(format!("{}.wzb", "a".repeat(170)));
    let built = wzi(
        &root,
        &[
            "build",
            "--output",
            artifact.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert!(built.status.success(), "{}", combined_output(&built));
    assert!(wizrt::decode(&std::fs::read(&artifact).unwrap()).is_ok());
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_refused_build_leaves_no_artifact_or_stage() {
    let root = project("build-refusal");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {\n    let values = [1, 2, 3]\n}\n",
    )
    .expect("source");
    let artifact = root.join("refused.wzb");
    let output = wzi(
        &root,
        &[
            "build",
            "--output",
            artifact.to_str().expect("temporary path is UTF-8"),
        ],
    );
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(!artifact.exists());
    assert_no_build_stage(&root);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn an_entry_error_is_host_stderr_not_a_guest_exit() {
    let root = project("entry-error");
    std::fs::write(
        root.join("src/main.wzi"),
        include_str!(
            "../../wizc/tests/fixtures/embedded/programs/termination/entry_results_are_host_outcomes-01.wzi"
        ),
    )
    .expect("write");
    let output = wzi(&root, &["run"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(output.stdout.is_empty(), "{}", combined_output(&output));
    assert_eq!(String::from_utf8_lossy(&output.stderr), "guest:problem");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// The predictability study's answer keys are what `wzi run` prints, byte for byte.
#[test]
fn every_predictability_snippet_runs_as_its_answer_key_says() {
    let study = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/predictability");
    let snippets = study.join("snippets");
    let stems = |dir: &Path, extension: &str| {
        let mut stems: Vec<String> = std::fs::read_dir(dir)
            .expect("study directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|found| found == extension))
            .map(|path| path.file_stem().unwrap().to_string_lossy().into_owned())
            .collect();
        stems.sort();
        stems
    };
    let names = stems(&snippets, "wzi");
    assert_eq!(names.len(), 16, "{names:?}");
    assert_eq!(
        names,
        stems(&study.join("expected"), "txt"),
        "one key per snippet"
    );
    for name in names {
        let file = format!("{name}.wzi");
        let output = wzi(&snippets, &["run", &file]);
        let mut observed = format!(
            "exit {}\n--- stdout\n{}--- stderr\n{}--- effects\n",
            output.status.code().expect("exit status"),
            String::from_utf8_lossy(&output.stdout),
            String::from_utf8_lossy(&output.stderr),
        );
        let effects = wzi(&snippets, &["effects", "--json", &file]);
        assert!(effects.status.success(), "{}", combined_output(&effects));
        let effects: serde_json::Value = serde_json::from_slice(&effects.stdout).unwrap();
        let words = |value: &serde_json::Value| {
            let words: Vec<&str> = value
                .as_array()
                .expect("a list")
                .iter()
                .map(|word| word.as_str().expect("a word"))
                .collect();
            words.join(", ")
        };
        for function in effects["effects"].as_array().expect("effects") {
            writeln!(
                observed,
                "{}: uses [{}] behavior [{}] forwards [{}]",
                function["function"].as_str().expect("name"),
                words(&function["inferred"]),
                words(&function["behavior"]),
                words(&function["forwards"]),
            )
            .unwrap();
        }
        let key = std::fs::read_to_string(study.join("expected").join(format!("{name}.txt")))
            .expect("answer key");
        assert_eq!(observed, key, "{name}");
    }
}

#[test]
fn a_file_with_no_main_is_a_usage_error_and_not_a_panic() {
    let root = project("nomain");
    std::fs::write(root.join("lib.wzi"), "pub fn f() -> Int {\n    1\n}\n").expect("write");
    let output = wzi(&root, &["run", "lib.wzi"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let text = combined_output(&output);
    assert!(text.contains("has no `fn main()`"), "{text}");
    assert!(text.ends_with('\n'), "a message is a line: {text:?}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_program_that_does_not_check_fails_and_says_why() {
    let root = project("broken");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() uses io {\n    let n: Int = \"x\"\n    print(\"{n}\")\n}\n",
    )
    .expect("write");
    for args in [&["check"][..], &["run"][..], &["test"][..]] {
        let output = wzi(&root, args);
        assert!(!output.status.success(), "`wzi {}` passed", args.join(" "));
        assert!(
            combined_output(&output).contains("type-mismatch"),
            "`wzi {}`:\n{}",
            args.join(" "),
            combined_output(&output)
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn warnings_go_to_stderr_unless_the_report_is_the_product() {
    let root = project("warning-stream");
    std::fs::write(
        root.join("src/main.wzi"),
        "import std.fs as fs\n\nfn answer() -> Int {\n    42\n}\n\nfn main() uses io {\n    print(\"{answer()}\")\n}\n\ntest \"answer\" {\n    assert answer() == 42\n}\n",
    )
    .expect("write");
    let output = wzi(&root, &["run"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("redundant-import-alias"),
        "{}",
        combined_output(&output)
    );
    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", combined_output(&tested));
    assert!(!String::from_utf8_lossy(&tested.stdout).contains("redundant-import-alias"));
    assert!(String::from_utf8_lossy(&tested.stderr).contains("redundant-import-alias"));
    let checked = wzi(&root, &["check"]);
    assert!(String::from_utf8_lossy(&checked.stdout).contains("redundant-import-alias"));
    let refused = wzi(&root, &["check", "--deny-warnings"]);
    assert!(!refused.status.success(), "{}", combined_output(&refused));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_missing_file_is_a_message_and_not_a_stack_trace() {
    let root = project("missing");
    let output = wzi(&root, &["check", "nowhere.wzi"]);
    assert_eq!(output.status.code(), Some(1));
    let text = combined_output(&output);
    assert!(text.starts_with("error: cannot read"), "{text}");
    assert!(!text.contains("panicked"), "{text}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_applies_a_syntax_fix_before_running_the_program() {
    let root = project("fixable");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &main,
        "fn main() uses io {\n    var i = 0\n    while i < 2 {\n        i = i + 1;\n        print(\"tick\")\n    }\n}\n",
    )
    .expect("write");
    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    assert!(fixed.contains("i = i + 1"), "{fixed}");
    assert!(!fixed.contains(';'), "{fixed}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", combined_output(&checked));
    let ran = wzi(&root, &["run"]);
    assert_eq!(
        combined_output(&ran),
        "tick\ntick\n",
        "{}",
        combined_output(&ran)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_check_reports_a_syntax_fix_without_writing_it() {
    let root = project("fixcheck");
    let main = root.join("src/main.wzi");
    let before = "fn main() {\n    let value = 1;\n}\n";
    std::fs::write(&main, before).expect("write");
    let output = wzi(&root, &["fix", "--check"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert_eq!(std::fs::read_to_string(&main).expect("read"), before);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_applies_canonical_names_and_module_renames_as_one_project_change() {
    let root = project("fix-names");
    let old_module = root.join("src/HTTPClient.wzi");
    let new_module = root.join("src/http_client.wzi");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &old_module,
        "pub struct HTTPClient {\n    foo_2: Int\n}\n\npub let MAX_VALUE = 7\n\npub fn parseURL(fooBar: Int) -> HTTPClient {\n    HTTPClient(foo_2: fooBar + MAX_VALUE)\n}\n",
    )
    .expect("write module");
    std::fs::write(
        &main,
        "import HTTPClient as clientAPI\n\nfn main() {\n    let value = clientAPI.parseURL(fooBar: 1)\n    let _ = value.foo_2\n}\n",
    )
    .expect("write main");

    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(!old_module.exists());
    let module = std::fs::read_to_string(&new_module).expect("renamed module");
    let main = std::fs::read_to_string(&main).expect("main");
    assert!(module.contains("struct HttpClient"), "{module}");
    assert!(module.contains("let max_value"), "{module}");
    assert!(module.contains("fn parse_url(foo_bar: Int)"), "{module}");
    assert!(main.contains("import http_client as client_api"), "{main}");
    assert!(main.contains("client_api.parse_url(foo_bar: 1)"), "{main}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", combined_output(&checked));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_removes_an_alias_that_repeats_the_last_segment_and_keeps_a_rename() {
    let root = project("fix-redundant-alias");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &main,
        "import std.env as env\nimport std.fs as files\n\nfn main() uses env, fs.read {\n    let _ = env.args()\n    let _ = files.exists(\"x\")\n}\n",
    )
    .expect("write");
    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    assert!(
        fixed.starts_with("import std.env\nimport std.fs as files\n"),
        "{fixed}"
    );
    let checked = wzi(&root, &["check", "--deny-warnings"]);
    assert!(checked.status.success(), "{}", combined_output(&checked));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A bare import binds the module's name, so the rename carries the binding and its uses.
#[test]
fn fix_renames_a_module_with_its_implicit_import_binding() {
    let root = project("fix-import-before-names");
    let old_module = root.join("src/HTTPClient.wzi");
    let new_module = root.join("src/http_client.wzi");
    let main = root.join("src/main.wzi");
    std::fs::write(&old_module, "pub fn parseURL() -> Int {\n    1\n}\n").expect("write module");
    std::fs::write(
        &main,
        "import HTTPClient\n\nfn main() {\n    let _ = HTTPClient.parseURL()\n}\n",
    )
    .expect("write main");

    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(!old_module.exists());
    assert!(new_module.exists());
    let main = std::fs::read_to_string(&main).expect("main");
    assert!(main.contains("import http_client"), "{main}");
    assert!(main.contains("http_client.parse_url()"), "{main}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", combined_output(&checked));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_check_computes_the_whole_name_migration_without_writing_any_of_it() {
    let root = project("fix-names-check");
    let old_module = root.join("src/HTTPClient.wzi");
    let main = root.join("src/main.wzi");
    let module_before = "pub fn parseURL(fooBar: Int) -> Int {\n    fooBar\n}\n";
    let main_before = "import HTTPClient as clientAPI\n\nfn main() {\n    let _ = clientAPI.parseURL(fooBar: 1)\n}\n";
    std::fs::write(&old_module, module_before).expect("write module");
    std::fs::write(&main, main_before).expect("write main");

    let output = wzi(&root, &["fix", "--check"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert_eq!(
        std::fs::read_to_string(&old_module).expect("module"),
        module_before
    );
    assert_eq!(std::fs::read_to_string(&main).expect("main"), main_before);
    assert!(!root.join("src/http_client.wzi").exists());
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_name_collision_rejects_the_entire_fix_transaction() {
    let root = project("fix-name-collision");
    let module = root.join("src/HTTPClient.wzi");
    let before = "pub fn parseURL() -> Int {\n    1\n}\n\npub fn parse_url() -> Int {\n    2\n}\n";
    std::fs::write(&module, before).expect("write module");

    let output = wzi(&root, &["fix"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(
        combined_output(&output).contains("left unchanged"),
        "{}",
        combined_output(&output)
    );
    assert_eq!(std::fs::read_to_string(&module).expect("module"), before);
    assert!(!root.join("src/http_client.wzi").exists());
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn one_unformattable_file_aborts_the_whole_format_transaction() {
    let root = project("fmt-transaction");
    let formattable = root.join("src/formattable.wzi");
    let broken = root.join("src/broken.wzi");
    let formattable_before = "pub fn helper()->Int {1}\n";
    let broken_before = "fn broken(\n";
    std::fs::write(&formattable, formattable_before).expect("formattable source");
    std::fs::write(&broken, broken_before).expect("broken source");

    let output = wzi(&root, &["fmt", "src"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(
        combined_output(&output).contains("no files were changed"),
        "{}",
        combined_output(&output)
    );
    assert_eq!(
        std::fs::read_to_string(&formattable).expect("formattable source"),
        formattable_before
    );
    assert_eq!(
        std::fs::read_to_string(&broken).expect("broken source"),
        broken_before
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn overlapping_format_roots_edit_each_file_once() {
    let root = project("fmt-overlap");
    let main = root.join("src/main.wzi");
    let before = "fn main() uses io {print(\"Hello, world!\")}\n";
    std::fs::write(&main, before).expect("source");

    let output = wzi(&root, &["fmt", "src", "src/main.wzi"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert_eq!(
        std::fs::read_to_string(&main).expect("formatted source"),
        wizc::fmt::format(before).expect("canonical source")
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn format_keeps_hard_link_spellings_for_transaction_validation() {
    let root = project("fmt-hard-links");
    let first = root.join("src/a.wzi");
    let second = root.join("src/b.wzi");
    let before = "fn main() uses io {print(\"Hello, world!\")}\n";
    std::fs::write(&first, before).expect("source");
    std::fs::hard_link(&first, &second).expect("source hard link");

    let output = wzi(&root, &["fmt", "--json", "src"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("format failure");
    assert_eq!(report["error"]["code"], "duplicate-source");
    assert_eq!(std::fs::read_to_string(&first).expect("source"), before);
    assert_eq!(std::fs::read_to_string(&second).expect("alias"), before);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn format_does_not_follow_a_directory_symlink_cycle() {
    use std::os::unix::fs::symlink;

    let root = project("fmt-directory-cycle");
    symlink(".", root.join("src/loop")).expect("directory cycle");

    let output = wzi(&root, &["fmt", "--check", "src"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn recursive_format_does_not_follow_a_directory_symlink() {
    use std::os::unix::fs::symlink;

    let root = project("fmt-directory-symlink");
    let external = root.parent().expect("parent").join("external-sources");
    let source = external.join("outside.wzi");
    let before = "pub fn outside()->Int {1}\n";
    std::fs::create_dir(&external).expect("external directory");
    std::fs::write(&source, before).expect("external source");
    symlink(&external, root.join("src/external")).expect("directory symlink");

    let output = wzi(&root, &["fmt", "src"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert_eq!(
        std::fs::read_to_string(&source).expect("external source"),
        before
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn format_preserves_a_direct_source_symlink() {
    use std::os::unix::fs::symlink;

    let root = project("fmt-file-symlink");
    let target = root.join("linked-target");
    let link = root.join("src/linked.wzi");
    let before = "pub fn linked()->Int {1}\n";
    std::fs::write(&target, before).expect("target source");
    symlink(&target, &link).expect("source symlink");

    let output = wzi(&root, &["fmt", "src/linked.wzi"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("source symlink")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(&target).expect("formatted target"),
        wizc::fmt::format(before).expect("canonical source")
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[cfg(unix)]
#[test]
fn format_deduplicates_source_symlink_aliases() {
    use std::os::unix::fs::symlink;

    let root = project("fmt-file-alias");
    let target = root.join("src/main.wzi");
    let link = root.join("src/alias.wzi");
    let before = "fn main() uses io {print(\"Hello, world!\")}\n";
    std::fs::write(&target, before).expect("target source");
    symlink(&target, &link).expect("source symlink");

    let output = wzi(&root, &["fmt", "--json", "src/main.wzi", "src/alias.wzi"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("format report");
    assert_eq!(report["checked"], 1);
    assert_eq!(report["changed"].as_array().expect("changed").len(), 1);
    assert_eq!(report["applied"], true);
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("source symlink")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        std::fs::read_to_string(&target).expect("formatted target"),
        wizc::fmt::format(before).expect("canonical source")
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn format_rejects_a_directory_without_sources() {
    let root = project("fmt-empty-directory");
    let empty = root.join("empty");
    std::fs::create_dir(&empty).expect("empty directory");

    let output = wzi(&root, &["fmt", "--json", "empty"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("format failure");
    assert_eq!(report["error"]["code"], "no-sources");
    assert!(output.stderr.is_empty(), "{}", combined_output(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_failure_is_reported_in_the_format_that_was_asked_for() {
    let root = project("failure");
    for command in [
        "check",
        "capabilities",
        "effects",
        "doc",
        "explain-memory",
        "fix",
        "test",
    ] {
        let output = wzi(&root, &[command, "no-such-file.wzi", "--json"]);
        assert_eq!(output.status.code(), Some(1), "wzi {command}");
        let answer: serde_json::Value =
            serde_json::from_slice(&output.stdout).unwrap_or_else(|e| {
                panic!(
                    "`wzi {command} --json` answered in prose: {e}\n{}",
                    combined_output(&output)
                )
            });
        assert_eq!(answer["error"]["code"], "cannot-read", "wzi {command}");
        assert!(
            output.stderr.is_empty(),
            "`wzi {command} --json` also wrote prose: {}",
            String::from_utf8_lossy(&output.stderr)
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_failure_is_a_sarif_run_that_did_not_succeed() {
    let root = project("sarif-failure");
    let output = wzi(&root, &["check", "no-such-file.wzi", "--format", "sarif"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let log: serde_json::Value =
        serde_json::from_slice(&output.stdout).expect("a SARIF log, not prose");
    let run = &log["runs"][0];
    assert_eq!(run["invocations"][0]["executionSuccessful"], false);
    assert_eq!(
        run["invocations"][0]["toolExecutionNotifications"][0]["descriptor"]["id"],
        "cannot-read"
    );
    assert_eq!(run["results"].as_array().expect("results").len(), 0);
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_failure_without_a_format_flag_is_still_prose_on_stderr() {
    let root = project("failure-human");
    let output = wzi(&root, &["check", "no-such-file.wzi"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "{}", combined_output(&output));
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("error: cannot read"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `PathBuf::from("")` passes an existence guard and `root.join("src")` is then just `src`.
#[test]
fn a_project_name_that_is_not_a_name_is_refused_before_anything_is_written() {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-newname", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("src")).expect("temp");
    let precious = root.join("src/main.wzi");
    std::fs::write(&precious, "MINE\n").expect("write");

    for name in [
        "",
        "..",
        "../escaped",
        "a/b",
        "a\\",
        "fn",
        "1abc",
        "my proj",
        "a-b",
    ] {
        let output = wzi(&root, &["new", name]);
        assert_eq!(
            output.status.code(),
            Some(1),
            "`wzi new {name:?}` succeeded"
        );
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("is not a project name"),
            "`wzi new {name:?}`: {}",
            combined_output(&output)
        );
        assert_eq!(
            std::fs::read_to_string(&precious).expect("still there"),
            "MINE\n",
            "`wzi new {name:?}` overwrote the file it was standing in"
        );
    }

    let made = wzi(&root, &["new", "good_name"]);
    assert!(made.status.success(), "{}", combined_output(&made));
    assert!(root.join("good_name/src/main.wzi").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_explicit_format_wins_over_the_json_twin() {
    let root = project("format");
    let main = root.join("src/main.wzi");
    std::fs::write(&main, "fn main() {\n    let x: Int = \"s\"\n}\n").expect("write");

    let json = wzi(&root, &["check", "--json"]);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&json.stdout).is_ok(),
        "{}",
        combined_output(&json)
    );
    let human = wzi(&root, &["check", "--json", "--format", "human"]);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&human.stdout).is_err(),
        "`--format human` still gave JSON: {}",
        combined_output(&human)
    );
    assert!(
        combined_output(&human).contains("type-mismatch"),
        "{}",
        combined_output(&human)
    );
    let sarif = wzi(&root, &["check", "--json", "--format", "sarif"]);
    let log: serde_json::Value = serde_json::from_slice(&sarif.stdout).expect("a SARIF log");
    assert_eq!(log["version"], "2.1.0");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A directory named `#hash` must not truncate the URI at a fragment.
#[test]
fn a_sarif_uri_encodes_every_reserved_character() {
    let root = project("sarif-uri");
    let odd = root.join("src").join("a#b&c d");
    std::fs::create_dir_all(&odd).expect("temp");
    std::fs::write(odd.join("m n.wzi"), "fn f() -> Int {\n    nope\n}\n").expect("write");

    let output = wzi(
        &root,
        &["check", "src/a#b&c d/m n.wzi", "--format", "sarif"],
    );
    let log: serde_json::Value = serde_json::from_slice(&output.stdout).expect("a SARIF log");
    let uri = log["runs"][0]["results"][0]["locations"][0]["physicalLocation"]["artifactLocation"]
        ["uri"]
        .as_str()
        .expect("a uri");
    assert!(uri.contains("%23"), "`#` not encoded: {uri}");
    assert!(uri.contains("%26"), "`&` not encoded: {uri}");
    assert!(uri.contains("%20"), "a space not encoded: {uri}");
    assert!(!uri.contains('#'), "a fragment survived: {uri}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_restricted_launch_that_grants_process_warns_before_main() {
    let root = project("unconfined-child");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &main,
        "import std.process

fn main(caps: Caps) uses io, process {
    let runner = process.runner(caps)
    let cmd = process.Command(exe: \"x\", argv: [], cwd: \".\", env: [], stdin: process.Stdio.Null, stdout: process.Stdio.Null, stderr: process.Stdio.Null)
    let _ = process.spawn(runner, cmd)
    print(\"ran\")
}
",
    )
    .expect("write");
    let restricted = wzi(&root, &["run", "--allow", "io", "--allow", "process"]);
    assert!(
        restricted.status.success(),
        "{}",
        combined_output(&restricted)
    );
    let stderr = String::from_utf8_lossy(&restricted.stderr);
    assert!(stderr.starts_with("warning[unconfined-child]"), "{stderr}");
    assert!(String::from_utf8_lossy(&restricted.stdout).contains("ran"));
    let open = wzi(&root, &["run"]);
    assert!(open.status.success(), "{}", combined_output(&open));
    assert!(!combined_output(&open).contains("unconfined-child"));
    let audited = wzi(&root, &["run", "--audit", "audit.json"]);
    assert!(audited.status.success(), "{}", combined_output(&audited));
    let report: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(root.join("audit.json")).unwrap()).unwrap();
    assert!(
        report["events"].as_array().unwrap().iter().any(|event| {
            event["kind"] == "exercised"
                && event["operation"] == "process.spawn"
                && event["boundary"] == "external-child"
                && event["enforcer"] == "unsupported"
        }),
        "{report}"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// Tested on the binary because the failure that matters is a flag parsed and not applied.
#[test]
fn a_program_cannot_do_what_it_was_not_allowed() {
    let root = project("authority");
    let main = root.join("src/main.wzi");
    std::fs::write(&main, "fn main() uses io {\n    print(\"touched\")\n}\n").expect("write");

    for grant in [vec!["--allow", "io"], vec![]] {
        let mut args = vec!["run"];
        args.extend(grant.iter().copied());
        let output = wzi(&root, &args);
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("touched"),
            "{}",
            combined_output(&output)
        );
    }

    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["run"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?} was allowed");
        assert!(
            !combined_output(&output).contains("touched"),
            "{:?} ran the program anyway: {}",
            args,
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("io"),
            "{}",
            combined_output(&output)
        );
    }

    let output = wzi(&root, &["run", "--allow", "nonsense"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(
        combined_output(&output).contains("nonsense"),
        "{}",
        combined_output(&output)
    );

    std::fs::write(&main, "fn main() {\n    let _ = 1 + 1\n}\n").expect("write");
    let output = wzi(&root, &["run", "--deny-all"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_test_block_cannot_do_what_it_was_not_allowed() {
    let root = project("test-authority");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {\n}\n\ntest \"touches the terminal\" {\n    print(\"touched\")\n}\n\ntest \"pure\" {\n    assert 1 + 1 == 2\n}\n",
    )
    .expect("write");

    for grant in [vec!["--allow", "io"], vec![]] {
        let mut args = vec!["test"];
        args.extend(grant.iter().copied());
        let output = wzi(&root, &args);
        assert!(
            output.status.success(),
            "{:?}: {}",
            args,
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("test touches the terminal ... ok"),
            "{}",
            combined_output(&output)
        );
    }

    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["test"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{args:?} was allowed");
        assert!(
            !combined_output(&output).contains("touched"),
            "{}",
            combined_output(&output)
        );
        assert!(
            !combined_output(&output).contains("passed"),
            "{}",
            combined_output(&output)
        );
        assert!(
            combined_output(&output).contains("these tests use io, which you did not allow"),
            "{}",
            combined_output(&output)
        );
    }

    // Only the tests about to run count: the pure one runs under nothing.
    let output = wzi(&root, &["test", "--deny-all", "--filter", "pure"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(
        combined_output(&output).contains("1 passed"),
        "{}",
        combined_output(&output)
    );

    let output = wzi(&root, &["test", "--deny-all", "--json"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout)
        .unwrap_or_else(|error| panic!("{error}: {}", combined_output(&output)));
    assert_eq!(answer["error"]["code"], "authority-withheld", "{answer}");

    let output = wzi(&root, &["test", "--allow", "nonsense"]);
    assert_eq!(
        output.status.code(),
        Some(1),
        "{}",
        combined_output(&output)
    );
    assert!(
        combined_output(&output).contains("nonsense"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// One growing program, so the flags gate every entry before it runs.
#[test]
fn a_session_cannot_do_what_it_was_not_allowed() {
    use std::io::Write;
    use std::process::Stdio;
    let session = |args: &[&str]| {
        let mut child = std::process::Command::new(env!("CARGO_BIN_EXE_wzi"))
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
            .write_all(b"let x = 1 + 1\nprint(\"{x}\")\n")
            .expect("write");
        let output = child.wait_with_output().expect("the repl ends");
        (output.status, combined_output(&output))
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
fn a_bare_entry_filename_still_finds_its_imports() {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-bare-entry", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    std::fs::write(
        root.join("reader.wzi"),
        "pub fn answer() -> Int {\n    42\n}\n",
    )
    .expect("write");
    std::fs::write(
        root.join("main.wzi"),
        "import reader\n\nfn main() uses io {\n    print(\"{reader.answer()}\")\n}\n",
    )
    .expect("write");
    for spelling in ["main.wzi", "./main.wzi"] {
        let output = wzi(&root, &["check", spelling]);
        assert!(
            output.status.success(),
            "{spelling}: {}",
            combined_output(&output)
        );
    }
    let output = wzi(&root, &["run", "main.wzi"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(
        combined_output(&output).contains("42"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn an_empty_capability_report_claims_no_authority_not_purity() {
    let root = project("authority-free-wording");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {\n    let _ = 1 + 1\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["capabilities"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let text = combined_output(&output);
    assert!(
        text.contains("nothing: no compiler-reported authority"),
        "{text}"
    );
    assert!(!text.contains("pure"), "{text}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn explain_answers_for_everything_it_lists() {
    let root = project("explain");
    let listed = wzi(&root, &["explain", "--list", "--json"]);
    assert!(listed.status.success(), "{}", combined_output(&listed));
    let codes: Vec<String> =
        serde_json::from_slice::<Vec<String>>(&listed.stdout).unwrap_or_else(|error| {
            panic!(
                "a JSON list of codes: {error}\n{}",
                combined_output(&listed)
            )
        });
    assert!(codes.len() > 10, "only {} codes", codes.len());

    for code in &codes {
        let output = wzi(&root, &["explain", code]);
        assert!(
            output.status.success(),
            "`{code}`: {}",
            combined_output(&output)
        );
        assert!(
            combined_output(&output).lines().count() > 2,
            "`{code}` answered in one line: {}",
            combined_output(&output)
        );
    }

    let output = wzi(&root, &["explain", "no-such-code"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        combined_output(&output).contains("--list"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `n++` carries a `MaybeIncorrect` fix-it, so `fix` declines it and the file still fails `wzi fmt`.
#[test]
fn fix_leaves_a_maybe_incorrect_fixit_and_still_succeeds() {
    let root = project("maybe");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &main,
        "fn main() uses io {\n    var n = 0;\n    n++\n    while n < 3 {\n        print(\"{n}\")\n        n += 1\n    }\n}\n",
    )
    .expect("write");
    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    assert!(!fixed.contains("0;"), "{fixed}");
    assert!(fixed.contains("n++"), "{fixed}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// [docs/design/tooling.md] rule 1: `effects`, `test`, `doc` and `explain-memory` answer in JSON.
#[test]
fn every_json_command_answers_in_json_on_a_broken_program() {
    let root = project("jsonshape");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn f() {\n    let x = 1\n    x = 2\n}\n\nfn main() uses io {\n    print(\"hi\")\n}\n",
    )
    .expect("write");

    for command in [
        "check",
        "capabilities",
        "effects",
        "test",
        "doc",
        "explain-memory",
    ] {
        let output = wzi(&root, &[command, "--json"]);
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            !stdout.trim().is_empty(),
            "`{command} --json` said nothing on stdout"
        );
        serde_json::from_str::<serde_json::Value>(&stdout).unwrap_or_else(|error| {
            panic!("`{command} --json` did not emit JSON: {error}\n{stdout}")
        });
        assert!(
            !stdout.contains("error["),
            "`{command} --json` mixed rendered diagnostics into its stdout:\n{stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_failing_test_carries_its_own_output() {
    let root = project("testoutput");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {\n}\n\n\
         test \"one\" {\n    print(\"from one\")\n    assert 1 == 1\n}\n\n\
         test \"two\" {\n    print(\"from two\")\n    assert 41 == 42\n}\n\n\
         test \"three\" {\n    print(\"from three\")\n    assert true\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["test"]);
    assert!(!output.status.success(), "{}", combined_output(&output));
    let text = combined_output(&output);

    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in\n{text}"))
    };
    assert!(at("test one ... ok") < at("test two ... FAILED"));
    assert!(at("test two ... FAILED") < at("test three ... ok"));

    let section = &text[at("---- two ----")..];
    assert!(section.contains("from two"), "{text}");
    assert!(section.contains("assertion failed: 41 == 42"), "{text}");
    assert!(
        !text.contains("from one"),
        "a passing test's output leaked:\n{text}"
    );
    assert!(
        !text.contains("from three"),
        "a passing test's output leaked:\n{text}"
    );

    let loud = combined_output(&wzi(&root, &["test", "--nocapture"]));
    assert!(loud.contains("from one"), "{loud}");
    assert!(loud.contains("from three"), "{loud}");

    let json = wzi(&root, &["test", "--json"]);
    let parsed: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("one JSON document");
    // By name: `wzi new` scaffolds a test of its own alongside these.
    let tests = parsed.as_array().expect("an array of tests");
    let two = tests
        .iter()
        .find(|test| test["test"] == "two")
        .expect("the failing test is in the results");
    assert_eq!(two["passed"], false);
    assert_eq!(
        two["output"],
        "from two
"
    );
    let seeded = wzi(&root, &["test", "--json", "--seed", "47"]);
    let parsed: serde_json::Value =
        serde_json::from_slice(&seeded.stdout).expect("one JSON document");
    let tests = parsed.as_array().expect("an array of tests");
    assert!(tests.iter().all(|test| test["seed"] == 47), "{parsed}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_filter_selects_tests_by_name() {
    let root = project("filter");
    std::fs::write(
        root.join("tests/main_test.wzi"),
        "test \"adding works\" {\n    assert 1 + 1 == 2\n}\n\n\
         test \"adding zero\" {\n    assert 1 + 0 == 1\n}\n\n\
         test \"multiplying\" {\n    assert 2 * 2 == 4\n}\n",
    )
    .expect("write");

    let all = wzi(&root, &["test"]);
    assert!(
        combined_output(&all).contains("3 passed"),
        "{}",
        combined_output(&all)
    );

    let some = wzi(&root, &["test", "--filter", "adding"]);
    assert!(some.status.success(), "{}", combined_output(&some));
    let text = combined_output(&some);
    assert!(text.contains("running 2 tests"), "{text}");
    assert!(
        text.contains("2 passed; 0 failed; 1 filtered out"),
        "{text}"
    );
    assert!(!text.contains("multiplying"), "{text}");

    let one = wzi(&root, &["test", "--filter", "adding zero"]);
    assert!(
        combined_output(&one).contains("running 1 test\n"),
        "{}",
        combined_output(&one)
    );

    let none = wzi(&root, &["test", "--filter", "subtracting"]);
    assert!(!none.status.success(), "{}", combined_output(&none));
    assert!(
        combined_output(&none).contains("no test matches `subtracting`"),
        "{}",
        combined_output(&none)
    );

    let json = wzi(&root, &["test", "--filter", "subtracting", "--json"]);
    let payload: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&json.stdout)).expect("JSON on stdout");
    assert_eq!(payload["error"]["code"], "no-test-matches");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn the_published_cli_reference_lists_exactly_the_commands_that_exist() {
    let help = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .arg("--help")
        .output()
        .expect("wzi --help runs");
    let help = String::from_utf8_lossy(&help.stdout);
    let commands: Vec<&str> = help
        .lines()
        .skip_while(|line| !line.starts_with("Commands:"))
        .skip(1)
        .take_while(|line| line.starts_with("  ") && !line.trim().is_empty())
        .filter_map(|line| line.split_whitespace().next())
        .filter(|name| *name != "help")
        .collect();
    assert!(commands.len() > 10, "{commands:?}");

    let page = include_str!("../../../site/src/content/docs/reference/cli.md");
    let documented: Vec<&str> = page
        .lines()
        .filter_map(|line| line.strip_prefix("| `"))
        .filter_map(|line| line.split('`').next())
        .collect();

    assert_eq!(
        commands, documented,
        "`wzi --help` and the published CLI reference disagree"
    );
}

#[test]
fn an_incomplete_summary_is_never_rendered_authority_free() {
    let root = project("incomplete-summary");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn helper() -> Int {\n    ???\n}\n\nfn main() uses io {\n    print(\"{helper()}\")\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["effects"]);
    let text = combined_output(&output);
    assert!(
        text.contains("helper: inferred: nothing found yet (incomplete"),
        "{text}"
    );
    assert!(text.contains("main: inferred: io (incomplete"), "{text}");
    assert!(!text.contains("authority-free"), "{text}");

    let output = wzi(&root, &["effects", "--json"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    let packet: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    let helper = packet["effects"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["function"] == "helper")
        .unwrap();
    assert_eq!(helper["inferred"], serde_json::json!([]));
    assert_eq!(helper["unknown"], true);
    assert!(helper.get("effects").is_none());

    let output = wzi(&root, &["capabilities"]);
    assert!(!output.status.success(), "{}", combined_output(&output));
    assert!(
        combined_output(&output).contains("may be incomplete"),
        "{}",
        combined_output(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn effects_distinguishes_inferred_authority_from_public_ceilings() {
    const BASE: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/public_authority_transition_base.wzi"
    );
    const UNCHANGED: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/public_authority_transition_unchanged.wzi"
    );
    const INCREASE: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/public_authority_transition_increase.wzi"
    );
    const CEILING: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/public_authority_transition_ceiling.wzi"
    );

    let root = project("public-authority-transitions");
    for (source, inferred, declared, reserved, human) in [
        (
            BASE,
            vec![],
            vec!["io"],
            vec!["io"],
            "answer: inferred: authority-free (declared ceiling: io) (reserves io)",
        ),
        (
            UNCHANGED,
            vec![],
            vec!["io"],
            vec!["io"],
            "answer: inferred: authority-free (declared ceiling: io) (reserves io)",
        ),
        (
            INCREASE,
            vec!["io"],
            vec!["io"],
            vec![],
            "answer: inferred: io (declared ceiling: io)",
        ),
        (
            BASE,
            vec![],
            vec!["io"],
            vec!["io"],
            "answer: inferred: authority-free (declared ceiling: io) (reserves io)",
        ),
        (
            CEILING,
            vec![],
            vec!["audit", "io"],
            vec!["audit", "io"],
            "answer: inferred: authority-free (declared ceiling: audit, io) (reserves audit, io)",
        ),
    ] {
        std::fs::write(root.join("src/main.wzi"), source).unwrap();
        let output = wzi(&root, &["effects"]);
        assert!(output.status.success(), "{}", combined_output(&output));
        assert!(
            combined_output(&output).contains(human),
            "{}",
            combined_output(&output)
        );
        let output = wzi(&root, &["effects", "--json"]);
        assert!(output.status.success(), "{}", combined_output(&output));
        let shown: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let answer = shown["effects"]
            .as_array()
            .unwrap()
            .iter()
            .find(|row| row["function"] == "answer")
            .unwrap();
        assert_eq!(answer["inferred"], serde_json::json!(inferred));
        assert_eq!(answer["declared"], serde_json::json!(declared));
        assert_eq!(answer["reserved"], serde_json::json!(reserved));
        assert_eq!(answer["unknown"], false);
        assert!(answer.get("effects").is_none());
    }
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn an_incomplete_manifest_answers_in_json_and_fails() {
    let root = project("incomplete-manifest-json");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn helper() -> Int {\n    ???\n}\n\nfn main() uses io {\n    print(\"{helper()}\")\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["capabilities", "--json"]);
    assert!(!output.status.success(), "{}", combined_output(&output));
    let stdout = String::from_utf8_lossy(&output.stdout);
    let manifest: serde_json::Value =
        serde_json::from_str(&stdout).unwrap_or_else(|error| panic!("not JSON: {error}\n{stdout}"));
    let why = manifest["unsound"].as_str().expect("a reason as data");
    assert!(why.contains("incomplete"), "{why}");
    assert_eq!(
        manifest["program"]["inferred"][0]["effect"], "io",
        "the lower bound is still reported"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn constant_callables_and_inout_slots_report_their_rows() {
    const CONSTANTS: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/a_constant_callable_exercises_its_row-01.wzi"
    );
    const SLOTS: &str = include_str!(
        "../../wizc/tests/fixtures/embedded/programs/effects/an_inout_function_slot_keeps_its_row-03.wzi"
    );
    let root = project("constant-callables");
    for (source, functions, test) in [
        (
            CONSTANTS,
            &["through_list", "through_field", "through_default", "main"][..],
            true,
        ),
        (SLOTS, &["by_ref", "by_receiver", "main"][..], false),
    ] {
        std::fs::write(root.join("src/main.wzi"), source).unwrap();
        let output = wzi(&root, &["effects", "--json"]);
        assert!(output.status.success(), "{}", combined_output(&output));
        let shown: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        let rows = shown["effects"].as_array().unwrap();
        for function in functions {
            let row = rows
                .iter()
                .find(|row| row["function"] == *function)
                .unwrap();
            assert_eq!(row["inferred"], serde_json::json!(["io"]), "{function}");
            assert_eq!(row["forwards"], serde_json::json!([]), "{function}");
        }

        let output = wzi(&root, &["capabilities", "--json"]);
        assert!(output.status.success(), "{}", combined_output(&output));
        let manifest: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(manifest["program"]["inferred"][0]["effect"], "io");
        assert_eq!(manifest["full_authority"], false);

        let refused = wzi(&root, &["run", "--deny-all"]);
        assert!(!refused.status.success(), "{}", combined_output(&refused));
        assert!(refused.stdout.is_empty(), "{}", combined_output(&refused));
        assert!(
            combined_output(&refused).contains("which you did not allow"),
            "{}",
            combined_output(&refused)
        );
        if test {
            let refused = wzi(&root, &["test", "--deny-all"]);
            assert_eq!(
                refused.status.code(),
                Some(1),
                "{}",
                combined_output(&refused)
            );
            assert!(
                !combined_output(&refused).contains("passed"),
                "{}",
                combined_output(&refused)
            );
            assert!(
                combined_output(&refused).contains("these tests use io, which you did not allow"),
                "{}",
                combined_output(&refused)
            );
        }
    }
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}

#[test]
fn documentation_is_produced_for_a_program_with_only_warnings() {
    let root = project("doc-warnings");
    std::fs::write(
        root.join("src/main.wzi"),
        "pub fn answer() -> Int {\n    ???\n}\n\nfn main() {}\n",
    )
    .unwrap();
    let output = wzi(&root, &["doc"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(String::from_utf8_lossy(&output.stdout).contains("answer"));
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("warning"),
        "{}",
        combined_output(&output)
    );
    let output = wzi(&root, &["doc", "--json"]);
    assert!(output.status.success(), "{}", combined_output(&output));
    assert!(output.stderr.is_empty(), "{}", combined_output(&output));
    let answer: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(answer["diagnostics"][0]["severity"], "warning", "{answer}");
    assert!(answer["modules"].is_array(), "{answer}");
    std::fs::write(root.join("src/main.wzi"), "fn main() { missing }\n").unwrap();
    let refused = wzi(&root, &["doc"]);
    assert!(!refused.status.success(), "{}", combined_output(&refused));
}

#[test]
fn authority_transition_refuses_a_directory_as_the_source_file() {
    let root = project("transition-directory");
    let output = wzi(
        &root,
        &[
            "authority-transition",
            ".",
            "src/main.wzi",
            "--before-line",
            "1",
            "--before-column",
            "1",
            "--after-line",
            "1",
            "--after-column",
            "1",
        ],
    );
    assert!(!output.status.success());
    let text = combined_output(&output);
    assert!(text.contains("is not a source file"), "{text}");
    assert!(!text.contains("compiler-invalidated"), "{text}");
}

#[test]
fn authority_transition_rows_share_one_indent() {
    let root = std::env::temp_dir().join(format!(
        "wizzy-authority-transition-rows-{}",
        std::process::id()
    ));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(root.join("before.wzi"), "pub fn answer() -> Int { 1 }\n").unwrap();
    std::fs::write(root.join("after.wzi"), "pub fn answer() -> Int { 2 }\n").unwrap();
    let output = wzi(&root, &transition_args_at_line("1"));
    assert!(output.status.success(), "{}", combined_output(&output));
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    for label in [
        "Inferred authority:",
        "Declared authority:",
        "Reserved headroom:",
        "Behavior:",
        "Added behavior:",
        "Removed behavior:",
    ] {
        assert!(
            stdout.contains(&format!("\n  {label}")),
            "{label}: {stdout}"
        );
    }
}

#[test]
fn a_failed_test_run_prints_the_seed_that_replays_it() {
    let root = project("test-seed");
    std::fs::write(
        root.join("src/main.wzi"),
        "import std.random\n\nfn main() {}\n\ntest \"drawn\" {\n    let drawn = random.int(1, 1000000)\n    print(\"drew {drawn}\")\n    assert(drawn == 0)\n}\n",
    )
    .unwrap();
    let output = wzi(&root, &["test"]);
    assert!(!output.status.success(), "{}", combined_output(&output));
    let stdout = String::from_utf8_lossy(&output.stdout).into_owned();
    let seed = stdout
        .lines()
        .find_map(|line| line.strip_prefix("seed: "))
        .unwrap_or_else(|| panic!("no seed in {stdout}"));
    let replay = wzi(&root, &["test", "--seed", seed]);
    assert_eq!(String::from_utf8_lossy(&replay.stdout), stdout);

    std::fs::write(
        root.join("src/main.wzi"),
        "fn main() {}\n\ntest \"passes\" {\n    assert(true)\n}\n",
    )
    .unwrap();
    let passed = wzi(&root, &["test"]);
    assert!(passed.status.success(), "{}", combined_output(&passed));
    assert!(!String::from_utf8_lossy(&passed.stdout).contains("seed:"));
}

fn write_main(root: &Path, source: &str) {
    std::fs::write(root.join("src/main.wzi"), source).unwrap();
}

const MINTS: &str = "import std.secrets\n\nfn main() uses io, secrets {\n    let token = secrets.token(32)\n    print(\"minted {token}\")\n    print(secrets.expose(token).unwrap())\n}\n";

#[test]
fn a_secret_prints_redacted_and_two_runs_draw_differently() {
    let root = project("secret-run");
    write_main(&root, MINTS);
    let first = wzi(&root, &["run"]);
    let second = wzi(&root, &["run"]);
    assert!(first.status.success(), "{}", combined_output(&first));
    let (first, second) = (
        String::from_utf8_lossy(&first.stdout).into_owned(),
        String::from_utf8_lossy(&second.stdout).into_owned(),
    );
    let lines: Vec<_> = first.lines().collect();
    assert_eq!(lines[0], "minted <redacted>");
    assert_eq!(lines[1].len(), 43);
    assert_eq!(second.lines().next(), Some("minted <redacted>"));
    assert_ne!(first, second);

    let denied = wzi(&root, &["run", "--deny-all"]);
    assert!(!denied.status.success());
    assert!(combined_output(&denied).contains("secrets"));
    let wrong = wzi(&root, &["run", "--allow", "io", "--allow", "random"]);
    assert!(!wrong.status.success());
    assert!(combined_output(&wrong).contains("secrets"));
}

#[test]
fn the_manifest_lists_secrets_apart_from_random() {
    let root = project("secret-manifest");
    write_main(
        &root,
        "import std.random\nimport std.secrets\n\npub fn roll() -> Int uses random {\n    random.int(1, 6)\n}\n\npub fn mint() -> Secret uses secrets {\n    secrets.token(8)\n}\n\nfn main() uses io, random, secrets {\n    let _ = mint()\n    print(\"{roll()}\")\n}\n",
    );
    let output = wzi(&root, &["capabilities", "--json"]);
    assert!(output.status.success(), "{}", combined_output(&output));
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
fn comparing_secrets_with_equals_is_refused_naming_the_fixed_time_function() {
    let root = project("secret-equality");
    write_main(
        &root,
        "import std.secrets\n\nfn main() uses secrets {\n    let a = secrets.wrap(\"x\")\n    let same = a == secrets.wrap(\"x\")\n}\n",
    );
    let output = wzi(&root, &["check"]);
    assert!(!output.status.success());
    let text = combined_output(&output);
    assert!(text.contains("secret-equality"), "{text}");
    assert!(text.contains("secrets.equal"), "{text}");
}

#[test]
fn a_failed_test_never_shows_the_secret_it_held() {
    let root = project("secret-test");
    write_main(
        &root,
        "import std.secrets\n\nfn main() {}\n\ntest \"leaks\" (caps: Caps) {\n    let secret = secrets.token(secrets.source(caps), 16)\n    panic(\"lost {secret} {secrets.expose(secret).unwrap()}\")\n}\n",
    );
    let output = wzi(&root, &["test", "--seed", "7"]);
    assert!(!output.status.success());
    let text = combined_output(&output);
    assert!(text.contains("lost <redacted> <redacted>"), "{text}");
}

#[test]
fn observations_of_a_run_that_drew_secrets_are_readable_by_their_owner_only() {
    let root = project("secret-observations");
    write_main(&root, MINTS);
    let output = wzi(&root, &["run", "--observations", "obs"]);
    assert!(output.status.success(), "{}", combined_output(&output));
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

#[test]
fn capabilities_tell_a_client_from_a_server_and_net_rolls_up_both() {
    let root = project("net-members");
    let effects = |source: &str| -> Vec<String> {
        write_main(&root, source);
        let output = wzi(&root, &["capabilities", "--json"]);
        assert!(output.status.success(), "{}", combined_output(&output));
        let value: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        value["program"]["inferred"]
            .as_array()
            .unwrap()
            .iter()
            .map(|row| row["effect"].as_str().unwrap().to_string())
            .collect()
    };
    let client = "import std.net\n\nfn main(caps: Caps) uses net.connect {\n    let host = net.host(caps, \"127.0.0.1\").unwrap()\n    let _ = net.connect(host, 80)\n}\n";
    let server = "import std.net\n\nfn main(caps: Caps) uses net.listen {\n    let host = net.host(caps, \"127.0.0.1\").unwrap()\n    let _ = net.listen(caps, net.Bind(host: host, port: 0))\n}\n";
    let both = "import std.net\n\nfn main(caps: Caps) uses net {\n    let host = net.host(caps, \"127.0.0.1\").unwrap()\n    let _ = net.connect(host, 80)\n    let _ = net.listen(caps, net.Bind(host: host, port: 0))\n}\n";
    assert_eq!(effects(client), ["net.connect"]);
    assert_eq!(effects(server), ["net.listen"]);
    let rolled = effects(both);
    assert!(
        rolled.iter().all(|effect| effect.starts_with("net")),
        "{rolled:?}"
    );
    write_main(
        &root,
        &client.replace("uses net.connect", "uses net.listen"),
    );
    let refused = wzi(&root, &["check"]);
    assert!(!refused.status.success());
    assert!(
        combined_output(&refused).contains("net.connect"),
        "{}",
        combined_output(&refused)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

struct Reaped(std::process::Child);

impl Drop for Reaped {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn get(port: &str, target: &str, headers: &str) -> String {
    use std::io::{Read as _, Write as _};
    let mut stream =
        std::net::TcpStream::connect(("127.0.0.1", port.parse::<u16>().unwrap())).unwrap();
    stream
        .set_read_timeout(Some(std::time::Duration::from_mins(1)))
        .unwrap();
    let request = format!("GET {target} HTTP/1.1\r\nhost: x\r\n{headers}\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = String::new();
    stream.read_to_string(&mut answer).unwrap();
    answer
}

#[test]
fn the_preview_service_serves_and_verifies_its_session_token_in_both_modes() {
    use std::io::BufRead as _;
    let example =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/v0.3/http_service.wzi");
    let source = std::fs::read_to_string(example).unwrap();
    assert!(source.contains("port: 8080"));
    let restricted = [
        "--allow",
        "io",
        "--allow",
        "secrets",
        "--allow",
        "net.listen:127.0.0.1:0",
    ];
    let modes: [(&str, &[&str]); 2] = [("open", &[]), ("restricted", &restricted)];
    for (mode, flags) in modes {
        let root = project(&format!("http-service-{mode}"));
        let file = root.join("src/service.wzi");
        std::fs::write(&file, source.replace("port: 8080", "port: 0")).unwrap();
        let mut service = Reaped(
            Command::new(env!("CARGO_BIN_EXE_wzi"))
                .current_dir(&root)
                .args(["run", "src/service.wzi"])
                .args(flags)
                .stdout(std::process::Stdio::piped())
                .spawn()
                .unwrap(),
        );
        let stdout = service.0.stdout.take().unwrap();
        let (sender, heard) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut lines = std::io::BufReader::new(stdout).lines();
            let announced: Vec<String> = lines.by_ref().take(2).map(Result::unwrap).collect();
            let _ = sender.send(announced);
            for _ in lines {}
        });
        let announced = heard
            .recv_timeout(std::time::Duration::from_mins(2))
            .expect("the service says where it listens");
        let port = announced[0]
            .strip_prefix("listening on :")
            .expect(&announced[0]);
        let token = announced[1]
            .strip_prefix("preview token ")
            .expect(&announced[1]);
        assert_eq!(token.len(), 43, "{mode}");
        let greet = get(port, "/greet?name=Ada", "");
        assert!(greet.starts_with("HTTP/1.1 200 OK\r\n"), "{mode}: {greet}");
        assert!(
            greet.ends_with(r#"{"name":"Ada","message":"Hello, Ada!"}"#),
            "{mode}: {greet}"
        );
        let health = get(port, "/health", "");
        assert!(
            health.starts_with("HTTP/1.1 200 OK\r\n") && health.ends_with("\r\n\r\nup"),
            "{mode}: {health}"
        );
        assert!(get(port, "/elsewhere", "").starts_with("HTTP/1.1 404 Not Found\r\n"));
        let anonymous = get(port, "/preview", "");
        assert!(
            anonymous.starts_with("HTTP/1.1 401 "),
            "{mode}: {anonymous}"
        );
        let guess = get(port, "/preview", "x-preview-token: not-the-token\r\n");
        assert!(guess.starts_with("HTTP/1.1 401 "), "{mode}: {guess}");
        let shown = get(port, "/preview", &format!("x-preview-token: {token}\r\n"));
        assert!(
            shown.starts_with("HTTP/1.1 200 OK\r\n") && shown.ends_with("preview preview"),
            "{mode}: {shown}"
        );
        let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
    }
}

const CAPABILITIES: &str = include_str!("../../../examples/v0.3/capabilities.wzi");
const CANCELLATION: &str = include_str!(
    "../../wizc/tests/fixtures/embedded/programs/concurrency/a_failing_child_cancels_its_siblings_and_re_raises-01.wzi"
);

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
    assert!(plain.status.success(), "{}", combined_output(&plain));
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
    assert!(plain.status.success(), "{}", combined_output(&plain));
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

#[test]
fn an_abnormal_exit_still_writes_a_complete_report() {
    let cases: [(&str, &str, &[&str]); 4] = [
        (
            "panic",
            "fn main() uses io {\n    print(\"before\")\n    panic(\"boom\")\n}\n",
            &[],
        ),
        (
            "exit",
            "fn main() uses io, proc {\n    print(\"before\")\n    exit(3)\n}\n",
            &[],
        ),
        (
            "limit",
            "fn down(n: Int) -> Int {\n    down(n + 1) + 1\n}\n\nfn main() uses io {\n    print(\"before\")\n    print(\"{down(0)}\")\n}\n",
            &["--max-call-depth", "8"],
        ),
        ("cancellation", CANCELLATION, &[]),
    ];
    for (name, program, flags) in cases {
        let dir = scratch(name, &[("main.wzi", program)]);
        let mut plain = vec!["run", "main.wzi"];
        plain.extend(flags);
        let mut audited = plain.clone();
        audited.extend(["--audit", "audit.json"]);
        let plain = wzi(&dir, &plain);
        let audited = wzi(&dir, &audited);
        assert_ne!(plain.status.code(), Some(0), "{name} ended cleanly");
        assert_eq!(plain.status.code(), audited.status.code(), "{name}");
        assert_eq!(plain.stdout, audited.stdout, "{name}");
        assert_complete(&audit_report(&dir));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_test_audit_aggregates_per_block() {
    let tests = "import std.fs

test \"a narrowed directory cannot write\" (caps: Caps) {
    let data = fs.read_only(caps, \".\").unwrap()
    assert data.write_text(\"x\", \"y\").is_err()
}

test \"a narrowed directory reads\" (caps: Caps) {
    let data = fs.read_only(caps, \".\").unwrap()
    assert data.exists(\"tests.wzi\").unwrap()
}
";
    let dir = scratch("tests", &[("tests.wzi", tests)]);
    let plain = wzi(&dir, &["test", "tests.wzi"]);
    let audited = wzi(&dir, &["test", "tests.wzi", "--audit", "audit.json"]);
    assert!(plain.status.success(), "{}", combined_output(&plain));
    assert_eq!(plain.status.code(), audited.status.code());
    assert_eq!(plain.stdout, audited.stdout);

    let report = audit_report(&dir);
    assert_complete(&report);
    let blocks = report["summary"]["blocks"].as_array().expect("blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(blocks[0]["test"], "a narrowed directory cannot write");
    assert_eq!(blocks[0]["first"], 0);
    let total: u64 = blocks.iter().map(|b| b["events"].as_u64().unwrap()).sum();
    assert_eq!(total, report["summary"]["events"]);
    assert_eq!(blocks[1]["first"], blocks[0]["events"]);
    for kind in ["minted", "attenuated", "denied", "exercised"] {
        assert!(kinds(&report).contains(kind), "{kind}: {report}");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_session_audit_is_written_when_the_session_ends() {
    use std::io::Write;
    use std::process::Stdio;
    let dir = scratch("session", &[]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(&dir)
        .args(["repl", "--audit", "audit.json"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("the repl starts");
    child
        .stdin
        .take()
        .expect("stdin")
        .write_all(b"print(\"hello\")\n")
        .expect("write");
    let output = child.wait_with_output().expect("the repl ends");
    assert!(output.status.success(), "{}", combined_output(&output));
    let report = audit_report(&dir);
    assert_complete(&report);
    assert_eq!(report["mode"], "open");
    assert!(
        report["events"]
            .as_array()
            .expect("events")
            .iter()
            .any(|event| event["kind"] == "exercised" && event["effect"] == "io")
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_existing_audit_file_is_never_replaced() {
    let dir = scratch(
        "existing",
        &[("main.wzi", "fn main() uses io {\n    print(\"x\")\n}\n")],
    );
    std::fs::write(dir.join("audit.json"), "mine").expect("write");
    let output = wzi(&dir, &["run", "main.wzi", "--audit", "audit.json"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(combined_output(&output).contains("audit report"));
    assert_eq!(
        std::fs::read_to_string(dir.join("audit.json")).expect("read"),
        "mine"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn no_launch_path_reads_standard_input() {
    use std::process::Stdio;
    let dir = scratch(
        "stdin",
        &[(
            "main.wzi",
            "fn main() uses io {\n    print(\"ran\")\n}\n\ntest \"runs\" {\n    assert true\n}\n",
        )],
    );
    let launches: [&[&str]; 7] = [
        &["run", "main.wzi"],
        &["run", "main.wzi", "--deny-all"],
        &["run", "main.wzi", "--allow", "nonsense"],
        &["run", "main.wzi", "--allow", "io", "--audit", "audit.json"],
        &["test", "main.wzi", "--deny-all"],
        &["test", "main.wzi", "--audit", "audit-tests.json"],
        &["repl", "--allow", "nonsense"],
    ];
    for args in launches {
        let mut child = Command::new(env!("CARGO_BIN_EXE_wzi"))
            .current_dir(&dir)
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("the toolchain runs");
        let deadline = std::time::Instant::now() + std::time::Duration::from_mins(1);
        while child.try_wait().expect("wait").is_none() {
            if std::time::Instant::now() > deadline {
                let _ = child.kill();
                panic!("{args:?} waited on standard input");
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
    }
    let _ = std::fs::remove_dir_all(&dir);
}

const INTEROP: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../evals/package-interop");

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("directory");
    for entry in std::fs::read_dir(from).expect("read") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

fn expected(name: &str) -> String {
    std::fs::read_to_string(Path::new(INTEROP).join("expected").join(name))
        .expect("an expected output")
        .replace("\r\n", "\n")
}

struct Witness {
    stdout: String,
    audit: Option<serde_json::Value>,
    received: Vec<Vec<u8>>,
}

fn narrowed(name: &str, restricted: bool, audited: bool) -> Witness {
    use std::io::Read as _;
    let parent = std::env::temp_dir().join(format!("wizzy-witness-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&parent);
    copy_tree(
        &Path::new(INTEROP).join("registry"),
        &parent.join("registry"),
    );
    let app = parent.join("narrowed");
    copy_tree(&Path::new(INTEROP).join("narrowed"), &app);
    let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("a free port");
    listener.set_nonblocking(true).expect("nonblocking");
    let port = listener.local_addr().expect("address").port().to_string();
    std::fs::write(app.join("data/port.txt"), &port).expect("port");
    let net = format!("net.connect:127.0.0.1:{port}");
    let mut args = vec!["run"];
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
    if audited {
        args.extend(["--audit", "audit.json"]);
    }
    let output = wzi(&app, &args);
    assert!(output.status.success(), "{}", combined_output(&output));
    let mut received = Vec::new();
    while let Ok((mut stream, _)) = listener.accept() {
        stream.set_nonblocking(false).expect("blocking");
        let mut bytes = Vec::new();
        stream.read_to_end(&mut bytes).expect("the package's bytes");
        received.push(bytes);
    }
    let audit = audited.then(|| audit_report(&app));
    let _ = std::fs::remove_dir_all(&parent);
    Witness {
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        audit,
        received,
    }
}

fn enforcers(report: &serde_json::Value) -> String {
    let mut lines: Vec<String> = Vec::new();
    for event in report["events"].as_array().expect("events") {
        let line = format!(
            "{} {} {}",
            event["kind"].as_str().expect("kind"),
            event["operation"].as_str().expect("operation"),
            event["enforcer"].as_str().expect("enforcer")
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
        let witness = narrowed(mode, restricted, false);
        assert_eq!(witness.stdout, expected("narrowed.out"), "{mode}");
        assert_eq!(
            witness.received,
            [b"metrics\n".to_vec()],
            "{mode}: only the permitted push reached the listener"
        );
    }
}

#[test]
fn the_witness_audit_names_an_enforcer_per_operation_in_both_modes() {
    for (mode, restricted) in [("open", false), ("restricted", true)] {
        let plain = narrowed(&format!("{mode}-plain"), restricted, false);
        let witness = narrowed(&format!("{mode}-audit"), restricted, true);
        assert_eq!(
            plain.stdout, witness.stdout,
            "{mode}: the audit changes no outcome"
        );
        let report = witness.audit.expect("an audit");
        assert_complete(&report);
        assert_eq!(report["mode"], mode);
        assert_eq!(enforcers(&report), expected("narrowed.audit"), "{mode}");
        let root = report["root"].as_array().expect("root");
        assert_eq!(
            root.contains(&serde_json::json!({ "effect": "fs.read", "target": "./data" })),
            restricted,
            "{mode}"
        );
    }
}
