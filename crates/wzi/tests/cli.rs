//! The CLI, driven the way a person drives it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn project(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-cli-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    let made = wzi(&root, &["new", "app"]);
    assert!(made.status.success(), "{}", combined_output(&made));
    root.join("app")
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
    for args in [&["check"][..], &["fmt", "--check"][..]] {
        let output = wzi(&root, args);
        assert!(output.status.success(), "{}", combined_output(&output));
    }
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
