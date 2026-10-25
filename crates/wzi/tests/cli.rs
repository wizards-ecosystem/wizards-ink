//! The CLI, driven the way a person drives it.
//!
//! Every command takes a file, a project directory, or nothing at all, and
//! the three used to disagree: a `wzi new` project could not be checked, run
//! or tested, and nothing here noticed because nothing here existed.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn out(output: &Output) -> String {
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

/// A scaffolded project, made the way `wzi new` makes one.
fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let made = wzi(&root, &["new", "app"]);
    assert!(made.status.success(), "{}", out(&made));
    root.join("app")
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
    let args = [
        "authority-transition",
        "before.wzi",
        "after.wzi",
        "--before-line",
        "1",
        "--before-column",
        "8",
        "--after-line",
        "1",
        "--after-column",
        "8",
    ];
    let result = wzi(&root, &args);
    assert!(result.status.success(), "{}", out(&result));
    assert!(out(&result).contains("Assessment: NoChange"));
    assert!(out(&result).contains("public authority-bound compatibility: Compatible"));
    let mut json_args = args.to_vec();
    json_args.push("--json");
    let result = wzi(&root, &json_args);
    assert!(result.status.success(), "{}", out(&result));
    let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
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
            "Assessment: Audit; public authority-bound compatibility: Compatible\n\
             Inferred authority exercise: Increased; effective authority bound: Unchanged",
            "audit",
            "compatible",
            "increased",
            "unchanged",
        ),
        (
            GROWTH,
            BEFORE,
            "Assessment: Changed; public authority-bound compatibility: Compatible\n\
             Inferred authority exercise: Decreased; effective authority bound: Unchanged",
            "changed",
            "compatible",
            "decreased",
            "unchanged",
        ),
        (
            BEFORE,
            CEILING,
            "Assessment: Changed; public authority-bound compatibility: EffectBreaking\n\
             Inferred authority exercise: Unchanged; effective authority bound: Widened",
            "changed",
            "effectBreaking",
            "unchanged",
            "widened",
        ),
    ] {
        std::fs::write(root.join("before.wzi"), before).unwrap();
        std::fs::write(root.join("after.wzi"), after).unwrap();
        let args = [
            "authority-transition",
            "before.wzi",
            "after.wzi",
            "--before-line",
            "3",
            "--before-column",
            "8",
            "--after-line",
            "3",
            "--after-column",
            "8",
        ];
        let result = wzi(&root, &args);
        assert!(result.status.success(), "{}", out(&result));
        assert!(out(&result).contains(text), "{}", out(&result));
        let mut json_args = args.to_vec();
        json_args.push("--json");
        let result = wzi(&root, &json_args);
        assert!(result.status.success(), "{}", out(&result));
        let value: serde_json::Value = serde_json::from_slice(&result.stdout).unwrap();
        assert_eq!(value["assessed"], true);
        assert_eq!(value["overall"], overall);
        assert_eq!(value["public_compatibility"], compatibility);
        assert_eq!(value["exercise"]["change"], exercise);
        assert_eq!(value["ceiling"]["change"], ceiling);
        assert_eq!(
            std::fs::read_to_string(root.join("before.wzi")).unwrap(),
            before
        );
    }
}

const EVERY_COMMAND: &[&[&str]] = &[
    &["check"],
    &["check", "--json"],
    &["check", "--format", "sarif"],
    &["run"],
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

#[test]
fn capabilities_reports_callable_declarations_without_widening_entry_authority() {
    let fixture = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../wizc/tests/fixtures/embedded/programs/authority/g053_manifest_rich_facts.wzi");
    let root = fixture.parent().unwrap();
    let file = fixture.file_name().unwrap().to_str().unwrap();
    let output = wzi(root, &["capabilities", file, "--json"]);
    assert!(output.status.success(), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
    for text in [
        "Reserved headroom: io",
        "Cleanup forwards: T",
        "where pending cancellation is also delivered",
        "does not bound synchronous host-callback duration",
    ] {
        assert!(out(&output).contains(text), "{}", out(&output));
    }
    let output = wzi(root, &["run", file, "--deny-all"]);
    assert!(output.status.success(), "{}", out(&output));
    assert!(output.stdout.is_empty() && output.stderr.is_empty());
}

#[test]
fn every_command_works_inside_a_project() {
    let root = project("inside");
    for args in EVERY_COMMAND {
        let output = wzi(&root, args);
        assert!(
            output.status.success(),
            "`wzi {}` failed:\n{}",
            args.join(" "),
            out(&output)
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn every_command_takes_the_project_as_an_argument() {
    let root = project("argument");
    let here = root.parent().expect("parent").to_path_buf();
    for args in EVERY_COMMAND {
        let mut with_path: Vec<&str> = args.to_vec();
        with_path.push("app");
        let output = wzi(&here, &with_path);
        assert!(
            output.status.success(),
            "`wzi {}` failed:\n{}",
            with_path.join(" "),
            out(&output)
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
    assert!(ran.status.success(), "{}", out(&ran));
    assert_eq!(out(&ran), "Hello, Wizzy!\n");

    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", out(&tested));
    assert!(out(&tested).contains("1 passed"), "{}", out(&tested));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn documentation_output_replaces_one_complete_regular_file() {
    let root = project("doc-output");
    let page = root.join("page.html");
    std::fs::write(&page, "incomplete").expect("old page");

    let output = wzi(&root, &["doc", "--out", "page.html"]);

    assert!(output.status.success(), "{}", out(&output));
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

    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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
    assert!(built.status.success(), "{}", out(&built));
    let bytes = std::fs::read(&artifact).expect("artifact");
    assert!(wizrt::decode(&bytes).is_ok());

    let repeated = wzi(&root, &["build", "--output", path]);
    assert_eq!(repeated.status.code(), Some(1), "{}", out(&repeated));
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
    assert_eq!(refused.status.code(), Some(1), "{}", out(&refused));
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
    assert_eq!(refused.status.code(), Some(1), "{}", out(&refused));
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
    assert_eq!(refused.status.code(), Some(1), "{}", out(&refused));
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
        out(&first),
        out(&second)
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
    assert!(first_build.status.success(), "{}", out(&first_build));
    assert!(second_build.status.success(), "{}", out(&second_build));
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
    assert!(built.status.success(), "{}", out(&built));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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
    for args in [&["run"][..], &["run", "--tree-walk"][..]] {
        let output = wzi(&root, args);
        assert_eq!(output.status.code(), Some(1), "{}", out(&output));
        assert!(output.stdout.is_empty(), "{}", out(&output));
        assert_eq!(String::from_utf8_lossy(&output.stderr), "guest:problem");
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// The predictability study's answer keys are what `wzi run` prints: exit
/// status, stdout and stderr, byte for byte.
#[test]
fn every_predictability_snippet_runs_as_its_answer_key_says() {
    let study = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../evals/predictability");
    let snippets = study.join("snippets");
    let stems = |dir: &Path, extension: &str| {
        let mut stems: Vec<String> = std::fs::read_dir(dir)
            .expect("study directory")
            .map(|entry| entry.expect("entry").path())
            .filter(|path| path.extension().is_some_and(|e| e == extension))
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
        assert!(effects.status.success(), "{}", out(&effects));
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
            observed.push_str(&format!(
                "{}: uses [{}] behavior [{}] forwards [{}]\n",
                function["function"].as_str().expect("name"),
                words(&function["inferred"]),
                words(&function["behavior"]),
                words(&function["forwards"]),
            ));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    let text = out(&output);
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
            out(&output).contains("type-mismatch"),
            "`wzi {}`:\n{}",
            args.join(" "),
            out(&output)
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
    for args in [&["run"][..], &["run", "--tree-walk"][..]] {
        let output = wzi(&root, args);
        assert!(output.status.success(), "{}", out(&output));
        assert_eq!(String::from_utf8_lossy(&output.stdout), "42\n");
        assert!(
            String::from_utf8_lossy(&output.stderr).contains("redundant-import-alias"),
            "{}",
            out(&output)
        );
    }
    let tested = wzi(&root, &["test"]);
    assert!(tested.status.success(), "{}", out(&tested));
    assert!(!String::from_utf8_lossy(&tested.stdout).contains("redundant-import-alias"));
    assert!(String::from_utf8_lossy(&tested.stderr).contains("redundant-import-alias"));
    let checked = wzi(&root, &["check"]);
    assert!(String::from_utf8_lossy(&checked.stdout).contains("redundant-import-alias"));
    let refused = wzi(&root, &["check", "--deny-warnings"]);
    assert!(!refused.status.success(), "{}", out(&refused));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn a_missing_file_is_a_message_and_not_a_stack_trace() {
    let root = project("missing");
    let output = wzi(&root, &["check", "nowhere.wzi"]);
    assert_eq!(output.status.code(), Some(1));
    let text = out(&output);
    assert!(text.starts_with("error: cannot read"), "{text}");
    assert!(!text.contains("panicked"), "{text}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_applies_a_syntax_fix_before_running_the_program() {
    // `fix` used to skip any file that did not parse, which is precisely the
    // file whose fixes are certain: the parser had already written the edit
    // and printed it, and nothing ever applied it.
    let root = project("fixable");
    let main = root.join("src/main.wzi");
    std::fs::write(
        &main,
        "fn main() uses io {\n    var i = 0\n    while i < 2 {\n        i = i + 1;\n        print(\"tick\")\n    }\n}\n",
    )
    .expect("write");
    let output = wzi(&root, &["fix"]);
    assert!(output.status.success(), "{}", out(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    assert!(fixed.contains("i = i + 1"), "{fixed}");
    assert!(!fixed.contains(';'), "{fixed}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", out(&checked));
    let ran = wzi(&root, &["run"]);
    assert_eq!(out(&ran), "tick\ntick\n", "{}", out(&ran));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

#[test]
fn fix_check_reports_a_syntax_fix_without_writing_it() {
    let root = project("fixcheck");
    let main = root.join("src/main.wzi");
    let before = "fn main() {\n    let value = 1;\n}\n";
    std::fs::write(&main, before).expect("write");
    let output = wzi(&root, &["fix", "--check"]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
    assert!(!old_module.exists());
    let module = std::fs::read_to_string(&new_module).expect("renamed module");
    let main = std::fs::read_to_string(&main).expect("main");
    assert!(module.contains("struct HttpClient"), "{module}");
    assert!(module.contains("let max_value"), "{module}");
    assert!(module.contains("fn parse_url(foo_bar: Int)"), "{module}");
    assert!(main.contains("import http_client as client_api"), "{main}");
    assert!(main.contains("client_api.parse_url(foo_bar: 1)"), "{main}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", out(&checked));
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
    assert!(output.status.success(), "{}", out(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    assert!(
        fixed.starts_with("import std.env\nimport std.fs as files\n"),
        "{fixed}"
    );
    let checked = wzi(&root, &["check", "--deny-warnings"]);
    assert!(checked.status.success(), "{}", out(&checked));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A bare import binds the module's name, so the canonical module rename
/// carries the binding and its uses with it.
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
    assert!(output.status.success(), "{}", out(&output));
    assert!(!old_module.exists());
    assert!(new_module.exists());
    let main = std::fs::read_to_string(&main).expect("main");
    assert!(main.contains("import http_client"), "{main}");
    assert!(main.contains("http_client.parse_url()"), "{main}");

    let checked = wzi(&root, &["check"]);
    assert!(checked.status.success(), "{}", out(&checked));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    assert!(out(&output).contains("left unchanged"), "{}", out(&output));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    assert!(
        out(&output).contains("no files were changed"),
        "{}",
        out(&output)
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
    assert!(output.status.success(), "{}", out(&output));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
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
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).expect("format failure");
    assert_eq!(report["error"]["code"], "no-sources");
    assert!(output.stderr.is_empty(), "{}", out(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A caller that asked for JSON gets JSON when the tool fails.
///
/// It used to get prose on stderr and an empty stdout, so the only way to learn
/// anything from a failed run was to parse English, which is the one thing the
/// JSON twin exists to prevent ([docs/design/tooling.md] rule 1).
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
                    out(&output)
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

/// SARIF has a place for a run that did not happen. A CI consumer that gets
/// prose instead cannot tell this apart from a clean run.
#[test]
fn a_failure_is_a_sarif_run_that_did_not_succeed() {
    let root = project("sarif-failure");
    let output = wzi(&root, &["check", "no-such-file.wzi", "--format", "sarif"]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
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

/// Human output is unchanged: prose on stderr, nothing on stdout.
#[test]
fn a_failure_without_a_format_flag_is_still_prose_on_stderr() {
    let root = project("failure-human");
    let output = wzi(&root, &["check", "no-such-file.wzi"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty(), "{}", out(&output));
    assert!(
        String::from_utf8_lossy(&output.stderr).starts_with("error: cannot read"),
        "{}",
        out(&output)
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `wzi new ""` scaffolded into the working directory and overwrote whatever
/// `src/main.wzi` was already there, with exit 0 and no prompt.
///
/// `PathBuf::from("")` does not exist, so the "already exists" guard passed,
/// and `root.join("src")` was just `src`. The other spellings are the same
/// hole: a name that is not an identifier is not a project name.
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
            out(&output)
        );
        assert_eq!(
            std::fs::read_to_string(&precious).expect("still there"),
            "MINE\n",
            "`wzi new {name:?}` overwrote the file it was standing in"
        );
    }

    let made = wzi(&root, &["new", "good_name"]);
    assert!(made.status.success(), "{}", out(&made));
    assert!(root.join("good_name/src/main.wzi").is_file());
    let _ = std::fs::remove_dir_all(&root);
}

/// `--format` names what the caller asked for, and `--json` names the twin.
///
/// `--format` had a default of `human`, which made a written `--format human`
/// indistinguishable from an absent one, so `--json --format human` gave JSON,
/// the opposite of what the comment beside it claimed.
#[test]
fn an_explicit_format_wins_over_the_json_twin() {
    let root = project("format");
    let main = root.join("src/main.wzi");
    std::fs::write(&main, "fn main() {\n    let x: Int = \"s\"\n}\n").expect("write");

    let json = wzi(&root, &["check", "--json"]);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&json.stdout).is_ok(),
        "{}",
        out(&json)
    );
    let human = wzi(&root, &["check", "--json", "--format", "human"]);
    assert!(
        serde_json::from_slice::<serde_json::Value>(&human.stdout).is_err(),
        "`--format human` still gave JSON: {}",
        out(&human)
    );
    assert!(out(&human).contains("type-mismatch"), "{}", out(&human));
    let sarif = wzi(&root, &["check", "--json", "--format", "sarif"]);
    let log: serde_json::Value = serde_json::from_slice(&sarif.stdout).expect("a SARIF log");
    assert_eq!(log["version"], "2.1.0");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A path is a URI, and a URI has more reserved characters than the space.
///
/// Only spaces were encoded, so a directory named `#hash` truncated the URI at
/// a fragment and any conformant reader saw a different file.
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

/// `--allow` and `--deny-all` are the only security surface the CLI has, and
/// they are tested here rather than only in the library because the failure
/// mode that matters is a flag parsed and not applied, which every
/// library-level test would still pass.
///
/// The check is exhaustive rather than best-effort: `main` takes no parameters,
/// so nothing it can reach is outside the effects the compiler proved
/// ([docs/design/authority.md]). Refusal therefore happens before the program
/// starts, not when it first tries something.
#[test]
fn a_program_cannot_do_what_it_was_not_allowed() {
    let root = project("authority");
    let main = root.join("src/main.wzi");
    std::fs::write(&main, "fn main() uses io {\n    print(\"touched\")\n}\n").expect("write");

    // Granted, by name and by namespace.
    for grant in [vec!["--allow", "io"], vec![]] {
        let mut args = vec!["run"];
        args.extend(grant.iter().copied());
        let output = wzi(&root, &args);
        assert!(output.status.success(), "{:?}: {}", args, out(&output));
        assert!(out(&output).contains("touched"), "{}", out(&output));
    }

    // Refused, and refused *before* it ran: nothing was printed.
    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["run"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{:?} was allowed", args);
        assert!(
            !out(&output).contains("touched"),
            "{:?} ran the program anyway: {}",
            args,
            out(&output)
        );
        assert!(out(&output).contains("io"), "{}", out(&output));
    }

    // A grant that names nothing is a mistake worth stopping for, not a grant
    // of nothing.
    let output = wzi(&root, &["run", "--allow", "nonsense"]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    assert!(out(&output).contains("nonsense"), "{}", out(&output));

    // A program that declares nothing runs under `--deny-all`, because there is
    // nothing to deny.
    std::fs::write(&main, "fn main() {\n    let _ = 1 + 1\n}\n").expect("write");
    let output = wzi(&root, &["run", "--deny-all"]);
    assert!(output.status.success(), "{}", out(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `wzi test` takes the flags `run` takes and checks them before any test starts.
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
        assert!(output.status.success(), "{:?}: {}", args, out(&output));
        assert!(
            out(&output).contains("test touches the terminal ... ok"),
            "{}",
            out(&output)
        );
    }

    for deny in [vec!["--deny-all"], vec!["--allow", "fs"]] {
        let mut args = vec!["test"];
        args.extend(deny.iter().copied());
        let output = wzi(&root, &args);
        assert_eq!(output.status.code(), Some(1), "{:?} was allowed", args);
        assert!(!out(&output).contains("touched"), "{}", out(&output));
        assert!(!out(&output).contains("passed"), "{}", out(&output));
        assert!(
            out(&output).contains("these tests use io, which you did not allow"),
            "{}",
            out(&output)
        );
    }

    // Only the tests about to run count: the pure one runs under nothing.
    let output = wzi(&root, &["test", "--deny-all", "--filter", "pure"]);
    assert!(output.status.success(), "{}", out(&output));
    assert!(out(&output).contains("1 passed"), "{}", out(&output));

    let output = wzi(&root, &["test", "--deny-all", "--json"]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    let answer: serde_json::Value =
        serde_json::from_slice(&output.stdout).unwrap_or_else(|e| panic!("{e}: {}", out(&output)));
    assert_eq!(answer["error"]["code"], "authority-withheld", "{answer}");

    let output = wzi(&root, &["test", "--allow", "nonsense"]);
    assert_eq!(output.status.code(), Some(1), "{}", out(&output));
    assert!(out(&output).contains("nonsense"), "{}", out(&output));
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
        (output.status, out(&output))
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
        assert!(output.status.success(), "{spelling}: {}", out(&output));
    }
    let output = wzi(&root, &["run", "main.wzi"]);
    assert!(output.status.success(), "{}", out(&output));
    assert!(out(&output).contains("42"), "{}", out(&output));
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
    assert!(output.status.success(), "{}", out(&output));
    let text = out(&output);
    assert!(
        text.contains("nothing: no compiler-reported authority"),
        "{text}"
    );
    assert!(!text.contains("pure"), "{text}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `wzi explain` answers for every code it lists, and says so honestly for one
/// it does not have.
#[test]
fn explain_answers_for_everything_it_lists() {
    let root = project("explain");
    let listed = wzi(&root, &["explain", "--list", "--json"]);
    assert!(listed.status.success(), "{}", out(&listed));
    let codes: Vec<String> = serde_json::from_slice::<Vec<String>>(&listed.stdout)
        .unwrap_or_else(|e| panic!("a JSON list of codes: {e}\n{}", out(&listed)));
    assert!(codes.len() > 10, "only {} codes", codes.len());

    for code in &codes {
        let output = wzi(&root, &["explain", code]);
        assert!(output.status.success(), "`{code}`: {}", out(&output));
        assert!(
            out(&output).lines().count() > 2,
            "`{code}` answered in one line: {}",
            out(&output)
        );
    }

    // And a code with no long form says which, rather than inventing one.
    let output = wzi(&root, &["explain", "no-such-code"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(out(&output).contains("--list"), "{}", out(&output));
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// A fix-it that is not machine-applicable is left alone, and leaving it does
/// not count as a failure.
///
/// `fix` writes a patch unformatted when the patch does not parse yet, because
/// the next round is what repairs it. Guarding that fallback against a fix-it
/// that *breaks* a file has to distinguish "still broken" from "broken by
/// this": `n++` carries a `MaybeIncorrect` fix-it, so `fix` correctly declines
/// to apply it and correctly leaves a file `wzi fmt` still refuses.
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
    assert!(output.status.success(), "{}", out(&output));
    let fixed = std::fs::read_to_string(&main).expect("read");
    // The certain punctuation fix was applied; the guess was not.
    assert!(!fixed.contains("0;"), "{fixed}");
    assert!(fixed.contains("n++"), "{fixed}");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `--json` answers in JSON even when the program does not check.
///
/// A caller that asked for JSON and got prose has to parse prose to learn
/// anything, which is the one thing the twin exists to prevent
/// (docs/design/tooling.md rule 1). Four commands broke it: `effects` printed
/// the rendered diagnostics to stdout and then the JSON after them, so the
/// stream parsed as neither, and `test`, `doc` and `explain-memory` printed
/// prose and no JSON at all.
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
        // And the prose did not leak out alongside it.
        assert!(
            !stdout.contains("error["),
            "`{command} --json` mixed rendered diagnostics into its stdout:\n{stdout}"
        );
    }
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// What a test printed belongs with that test.
///
/// Every test used to write to one shared stream, so everything printed
/// arrived in a single block before any result line, with nothing to say which
/// test wrote which line, and the results were grouped passes-then-failures,
/// so the two orders did not even match. Output is captured per test now:
/// results in source order, and a failure carries what its own test printed.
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
    assert!(!output.status.success(), "{}", out(&output));
    let text = out(&output);

    // Source order, not grouped by outcome.
    let at = |needle: &str| {
        text.find(needle)
            .unwrap_or_else(|| panic!("no {needle:?} in\n{text}"))
    };
    assert!(at("test one ... ok") < at("test two ... FAILED"));
    assert!(at("test two ... FAILED") < at("test three ... ok"));

    // The failure carries its own output and nobody else's.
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

    // `--nocapture` is for wanting it anyway.
    let loud = out(&wzi(&root, &["test", "--nocapture"]));
    assert!(loud.contains("from one"), "{loud}");
    assert!(loud.contains("from three"), "{loud}");

    // And the JSON twin is one document carrying both halves per test.
    let json = wzi(&root, &["test", "--json"]);
    let parsed: serde_json::Value =
        serde_json::from_slice(&json.stdout).expect("one JSON document");
    // By name: `wzi new` scaffolds a test of its own alongside these.
    let tests = parsed.as_array().expect("an array of tests");
    let two = tests
        .iter()
        .find(|t| t["test"] == "two")
        .expect("the failing test is in the results");
    assert_eq!(two["passed"], false);
    assert_eq!(
        two["output"],
        "from two
"
    );
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `--filter` selects by name, and a filter nothing matches is a failure
/// rather than a clean run of no tests: the one answer a test command must
/// never give.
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
    assert!(out(&all).contains("3 passed"), "{}", out(&all));

    let some = wzi(&root, &["test", "--filter", "adding"]);
    assert!(some.status.success(), "{}", out(&some));
    let text = out(&some);
    assert!(text.contains("running 2 tests"), "{text}");
    assert!(
        text.contains("2 passed; 0 failed; 1 filtered out"),
        "{text}"
    );
    assert!(!text.contains("multiplying"), "{text}");

    let one = wzi(&root, &["test", "--filter", "adding zero"]);
    assert!(out(&one).contains("running 1 test\n"), "{}", out(&one));

    let none = wzi(&root, &["test", "--filter", "subtracting"]);
    assert!(!none.status.success(), "{}", out(&none));
    assert!(
        out(&none).contains("no test matches `subtracting`"),
        "{}",
        out(&none)
    );

    let json = wzi(&root, &["test", "--filter", "subtracting", "--json"]);
    let payload: serde_json::Value =
        serde_json::from_str(&String::from_utf8_lossy(&json.stdout)).expect("JSON on stdout");
    assert_eq!(payload["error"]["code"], "no-test-matches");
    let _ = std::fs::remove_dir_all(root.parent().expect("parent"));
}

/// `--help` is the fact; the site page is prose that drifts.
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

/// A summary a hole left unknown is a lower bound. Rendering it as
/// `authority-free` would present the bound as a proof, and a manifest built
/// on it must say it may understate.
#[test]
fn an_incomplete_summary_is_never_rendered_authority_free() {
    let root = project("incomplete-summary");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn helper() -> Int {\n    ???\n}\n\nfn main() uses io {\n    print(\"{helper()}\")\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["effects"]);
    let text = out(&output);
    assert!(
        text.contains("helper: inferred: nothing found yet (incomplete"),
        "{text}"
    );
    assert!(text.contains("main: inferred: io (incomplete"), "{text}");
    assert!(!text.contains("authority-free"), "{text}");

    let output = wzi(&root, &["effects", "--json"]);
    assert!(output.status.success(), "{}", out(&output));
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
    assert!(!output.status.success(), "{}", out(&output));
    assert!(
        out(&output).contains("may be incomplete"),
        "{}",
        out(&output)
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
        assert!(output.status.success(), "{}", out(&output));
        assert!(out(&output).contains(human), "{}", out(&output));
        let output = wzi(&root, &["effects", "--json"]);
        assert!(output.status.success(), "{}", out(&output));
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

/// The JSON twin of `wzi capabilities` carries the incompleteness reason as
/// data and fails the same way the human rendering does.
#[test]
fn an_incomplete_manifest_answers_in_json_and_fails() {
    let root = project("incomplete-manifest-json");
    std::fs::write(
        root.join("src/main.wzi"),
        "fn helper() -> Int {\n    ???\n}\n\nfn main() uses io {\n    print(\"{helper()}\")\n}\n",
    )
    .expect("write");

    let output = wzi(&root, &["capabilities", "--json"]);
    assert!(!output.status.success(), "{}", out(&output));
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

/// A constant holding a function value, and a local lent to an `inout`
/// slot, carry their rows into every authority report: `wzi effects` and
/// `wzi capabilities` name the authority, and `--deny-all` refuses the run
/// and the test on both backends before the guest prints.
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
        assert!(output.status.success(), "{}", out(&output));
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
        assert!(output.status.success(), "{}", out(&output));
        let manifest: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
        assert_eq!(manifest["program"]["inferred"][0]["effect"], "io");
        assert_eq!(manifest["full_authority"], false);

        for flags in [
            vec!["run", "--deny-all"],
            vec!["run", "--tree-walk", "--deny-all"],
        ] {
            let refused = wzi(&root, &flags);
            assert!(!refused.status.success(), "{flags:?}: {}", out(&refused));
            assert!(refused.stdout.is_empty(), "{flags:?}: {}", out(&refused));
            assert!(
                out(&refused).contains("which you did not allow"),
                "{flags:?}: {}",
                out(&refused)
            );
        }
        if test {
            let refused = wzi(&root, &["test", "--deny-all"]);
            assert_eq!(refused.status.code(), Some(1), "{}", out(&refused));
            assert!(!out(&refused).contains("passed"), "{}", out(&refused));
            assert!(
                out(&refused).contains("these tests use io, which you did not allow"),
                "{}",
                out(&refused)
            );
        }
    }
    let _ = std::fs::remove_dir_all(root.parent().unwrap());
}
