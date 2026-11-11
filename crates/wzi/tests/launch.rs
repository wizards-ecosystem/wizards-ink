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
fn a_capability_entry_runs() {
    let dir = program("entry", ROOT);
    let ran = wzi(&dir, &["run", "main.wzi"]);
    assert!(ran.status.success(), "{}", combined_output(&ran));
    assert_eq!(String::from_utf8_lossy(&ran.stdout), "ran\n");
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

const SCOPED: &str = "import std.fs

fn tell(found: Result<fs.Dir, fs.Error>) -> String {
    match found {
        Ok(_) => \"opened\"
        Err(fs.Error.Denied(denial)) => \"denied {denial.enforcer}\"
        Err(_) => \"failed\"
    }
}

fn main(caps: Caps) uses fs.read, io {
    print(tell(fs.read_only(caps, \"data\")))
    print(tell(fs.read_only(caps, \".\")))
}

test \"the same bound holds in a test block\" (caps: Caps) {
    assert fs.read_only(caps, \"data\").is_ok()
    assert fs.read_only(caps, \"..\").is_err()
}
";

#[test]
fn a_scoped_grant_launches_and_bounds_the_narrowing_in_run_and_test() {
    let dir = program("scoped-bound", SCOPED);
    std::fs::create_dir_all(dir.join("data")).expect("data directory");
    let ran = wzi(
        &dir,
        &[
            "run",
            "main.wzi",
            "--allow",
            "fs.read:data",
            "--allow",
            "io",
        ],
    );
    assert!(ran.status.success(), "{}", combined_output(&ran));
    assert_eq!(
        String::from_utf8_lossy(&ran.stdout),
        "opened
denied HostEnforcement
"
    );
    let open = wzi(&dir, &["run", "main.wzi"]);
    assert_eq!(
        String::from_utf8_lossy(&open.stdout),
        "opened
opened
"
    );
    let tested = wzi(&dir, &["test", "main.wzi", "--allow", "fs.read:data"]);
    assert!(tested.status.success(), "{}", combined_output(&tested));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn a_target_on_an_effect_with_nothing_to_narrow_is_refused() {
    let dir = program("scoped", ROOT);
    let refused = wzi(&dir, &["run", "main.wzi", "--allow", "time:x"]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("`time` takes no target"),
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

const AMBIENT: [(&str, &str, &str); 3] = [
    (
        "fs.read:data",
        "import std.fs\n\nfn main(caps: Caps) uses fs.read, io {\n    print(\"{fs.exists(\"/\")}\")\n}\n",
        "fs.read",
    ),
    (
        "env:HOME",
        "import std.env\n\nfn main(caps: Caps) uses env, io {\n    print(\"{env.var(\"PATH\")}\")\n}\n",
        "env",
    ),
    (
        "fs.read:data",
        "import std.fs\n\nfn exists(path: String) -> Bool uses fs.read {\n    fs.exists(path)\n}\n\nfn main(caps: Caps) uses fs.read, io {\n    let probe = fn() -> Bool { exists(\"/\") }\n    print(\"{probe()}\")\n}\n",
        "fs.read",
    ),
];

#[test]
fn a_scoped_grant_never_covers_an_ambient_use_of_its_effect() {
    for (flag, source, effect) in AMBIENT {
        let dir = program("ambient", source);
        let refused = wzi(&dir, &["run", "main.wzi", "--allow", flag, "--allow", "io"]);
        let text = combined_output(&refused);
        assert!(!refused.status.success(), "{flag}: {text}");
        assert_eq!(String::from_utf8_lossy(&refused.stdout), "", "{flag}");
        assert!(
            text.contains(&format!("uses {effect} ambiently, and `--allow {flag}`")),
            "{text}"
        );
        let unbounded = wzi(
            &dir,
            &["run", "main.wzi", "--allow", effect, "--allow", "io"],
        );
        assert!(
            unbounded.status.success(),
            "{}",
            combined_output(&unbounded)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[test]
fn a_scoped_grant_never_covers_an_ambient_use_in_a_test_block() {
    let source = "import std.fs\n\ntest \"reads\" {\n    assert fs.exists(\"/\")\n}\n";
    let dir = program("ambient-test", source);
    let refused = wzi(&dir, &["test", "main.wzi", "--allow", "fs.read:data"]);
    let text = combined_output(&refused);
    assert!(!refused.status.success(), "{text}");
    assert!(text.contains("use fs.read ambiently"), "{text}");
    let _ = std::fs::remove_dir_all(&dir);
}
