//! Launching a capability-taking program, driven the way a person drives it.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const ROOT: &str = "\
fn consume(_caps: Caps) {}

fn main(caps: Caps) uses io {
    consume(caps)
    print(\"ran\")
}
";

const READS: &str = "\
import std.fs

fn main(caps: Caps) uses fs.read, io {
    consume(caps)
    let found = fs.exists(\"missing\")
    print(\"{found}\")
}

fn consume(_caps: Caps) {}
";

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

fn program(name: &str, source: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("wizzy-launch-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp");
    std::fs::write(root.join("main.wzi"), source).expect("write program");
    root
}

#[test]
fn a_capability_entry_runs_on_both_backends() {
    let dir = program("both", ROOT);
    for flags in [
        vec!["run", "main.wzi"],
        vec!["run", "main.wzi", "--tree-walk"],
    ] {
        let ran = wzi(&dir, &flags);
        assert!(ran.status.success(), "{}", combined_output(&ran));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "ran\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_narrowing_flag_covers_the_effects_the_entry_was_checked_to_need() {
    let dir = program("narrow", READS);
    for flags in [
        vec!["run", "main.wzi", "--allow", "fs.read", "--allow", "io"],
        vec!["run", "main.wzi", "--allow", "fs", "--allow", "io"],
        vec![
            "run", "main.wzi", "--allow", "io", "--allow", "fs", "--allow", "io",
        ],
    ] {
        let ran = wzi(&dir, &flags);
        assert!(ran.status.success(), "{flags:?}: {}", combined_output(&ran));
        assert_eq!(String::from_utf8_lossy(&ran.stdout), "false\n");
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_refused_launch_never_reaches_the_guest() {
    let dir = program("refused", ROOT);
    for flags in [
        vec!["run", "main.wzi", "--deny-all"],
        vec!["run", "main.wzi", "--allow", "fs.read"],
        vec!["run", "main.wzi", "--tree-walk", "--deny-all"],
    ] {
        let refused = wzi(&dir, &flags);
        assert!(
            !refused.status.success(),
            "{flags:?}: {}",
            combined_output(&refused)
        );
        assert_eq!(
            String::from_utf8_lossy(&refused.stdout),
            "",
            "{flags:?} produced guest output before refusing"
        );
        assert!(
            String::from_utf8_lossy(&refused.stderr).contains("which you did not allow"),
            "{flags:?}: {}",
            combined_output(&refused)
        );
    }
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_authority_free_capability_entry_survives_deny_all() {
    let dir = program(
        "free",
        "fn consume(_caps: Caps) {}\n\nfn main(caps: Caps) {\n    consume(caps)\n}\n",
    );
    let ran = wzi(&dir, &["run", "main.wzi", "--deny-all"]);
    assert!(ran.status.success(), "{}", combined_output(&ran));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_scoped_grant_is_still_refused() {
    let dir = program("scoped", ROOT);
    let refused = wzi(&dir, &["run", "main.wzi", "--allow", "net:api.example.com"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("narrows an effect to one target"),
        "{}",
        combined_output(&refused)
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn building_a_capability_entry_writes_no_artifact() {
    let dir = program("build", ROOT);
    let destination = dir.join("program.wzb");
    let refused = wzi(&dir, &["build", "main.wzi", "--output", "program.wzb"]);
    assert!(!refused.status.success(), "{}", combined_output(&refused));
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("portable bytecode v1"),
        "{}",
        combined_output(&refused)
    );
    assert!(!destination.exists(), "a refused build left an artifact");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn an_existing_artifact_survives_a_refused_build() {
    let dir = program(
        "clobber",
        "fn main() uses io {\n    print(\"portable\")\n}\n",
    );
    let destination = dir.join("program.wzb");
    let built = wzi(&dir, &["build", "main.wzi", "--output", "program.wzb"]);
    assert!(built.status.success(), "{}", combined_output(&built));
    let before = std::fs::read(&destination).expect("the artifact");

    std::fs::write(dir.join("main.wzi"), ROOT).expect("rewrite program");
    let refused = wzi(&dir, &["build", "main.wzi", "--output", "program.wzb"]);
    assert!(!refused.status.success(), "{}", combined_output(&refused));
    assert_eq!(
        std::fs::read(&destination).expect("the artifact"),
        before,
        "a refused build modified an existing destination"
    );
    let _ = std::fs::remove_dir_all(&dir);
}
