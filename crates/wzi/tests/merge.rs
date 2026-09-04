//! `wzi merge` — the git merge driver, driven the way git drives it.
//!
//! `merge.rs` has tests for the decision; this has tests for the *driver*,
//! which is the part with consequences. Git hands it four paths, reads the exit
//! status, and then leaves on disk whatever the driver wrote — so a driver that
//! exits wrong, or declines without writing anything, hands back a
//! clean-looking file with one branch's work missing from it. That failure is
//! silent, and it is the one this file is here to stop.

use std::path::PathBuf;
use std::process::{Command, Output};

fn wzi(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn wzi_without_git(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .args(args)
        .env("PATH", "")
        .output()
        .expect("the toolchain runs")
}

/// A scratch directory holding the three sides git would pass.
struct Sides {
    dir: PathBuf,
    base: PathBuf,
    ours: PathBuf,
    theirs: PathBuf,
}

impl Sides {
    fn new(name: &str, base: &str, ours: &str, theirs: &str) -> Sides {
        let dir = std::env::temp_dir().join(format!("wizzy-merge-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp");
        let write = |what: &str, text: &str| {
            let path = dir.join(what);
            std::fs::write(&path, text).expect("write");
            path
        };
        Sides {
            base: write("base.wzi", base),
            ours: write("ours.wzi", ours),
            theirs: write("theirs.wzi", theirs),
            dir,
        }
    }

    /// Exactly what git runs: `wzi merge %O %A %B` with the result written back
    /// over `%A`.
    fn run(&self) -> Output {
        wzi(&[
            "merge",
            &self.base.display().to_string(),
            &self.ours.display().to_string(),
            &self.theirs.display().to_string(),
        ])
    }

    fn ours_now(&self) -> String {
        std::fs::read_to_string(&self.ours).expect("ours still exists")
    }
}

impl Drop for Sides {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

const PURE: &str = "fn work(n: Int) -> Int {\n    n + 1\n}\n";

/// Two sides that added different effects to the same clause is the case this
/// driver exists for: the union is the answer, and neither side has to
/// resolve it by hand.
#[test]
fn two_sides_that_differ_only_in_effects_are_merged() {
    let sides = Sides::new(
        "effects",
        "fn work(n: Int) -> Int {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n",
    );
    let output = sides.run();
    assert!(
        output.status.success(),
        "declined a merge it can do: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let merged = sides.ours_now();
    assert!(merged.contains("uses fs.read, io"), "{merged}");
    // And what it wrote is canonical, so `wzi fmt` will not churn it and the
    // next merge sees the same bytes on both sides.
    assert_eq!(
        wizc::fmt::format(&merged).expect("the result formats"),
        merged,
        "the driver wrote something `wzi fmt` would rewrite"
    );
}

#[test]
fn different_public_headroom_is_left_for_a_human() {
    let sides = Sides::new(
        "public-headroom",
        "pub fn work(n: Int) -> Int {\n    n + 1\n}\n",
        "pub fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
        "pub fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n",
    );
    let output = sides.run();
    assert!(
        !output.status.success(),
        "invented an unapproved public contract"
    );
    let merged = sides.ours_now();
    assert!(merged.contains("uses io"), "ours disappeared: {merged}");
    assert!(
        merged.contains("uses fs.read"),
        "theirs disappeared: {merged}"
    );
}

/// Identical sides are a merge, whatever else is in them.
#[test]
fn identical_sides_need_no_thought() {
    let sides = Sides::new("identical", PURE, PURE, PURE);
    assert!(sides.run().status.success());
    assert_eq!(sides.ours_now(), PURE);
}

/// Declining is not the same as doing nothing.
///
/// Git marks the path unmerged and leaves whatever is on disk, so a driver that
/// refuses without writing hands back the pre-merge file — which looks clean and
/// is missing the other branch's work.
#[test]
fn declining_still_leaves_something_on_disk() {
    let sides = Sides::new(
        "conflict",
        "fn work(n: Int) -> Int {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int {\n    n + 100\n}\n",
        "fn work(n: Int) -> Int {\n    n - 7\n}\n",
    );
    let output = sides.run();
    assert!(
        !output.status.success(),
        "a real conflict was reported as merged"
    );
    let left = sides.ours_now();
    assert!(!left.is_empty(), "it wrote nothing at all");
    // Both sides' work is reachable: either as conflict markers, or as whatever
    // `git merge-file` produced.
    assert!(
        left.contains("100") && left.contains("- 7"),
        "one side's work is gone:\n{left}"
    );
    assert!(
        !String::from_utf8_lossy(&output.stderr).is_empty(),
        "it declined without saying why"
    );
}

#[test]
fn ordinary_nonconflicting_changes_fall_back_without_touching_the_target_in_place() {
    let base = "fn first() -> Int {\n    1\n}\n\nfn second() -> Int {\n    2\n}\n";
    let ours = "fn first() -> Int {\n    10\n}\n\nfn second() -> Int {\n    2\n}\n";
    let theirs = "fn first() -> Int {\n    1\n}\n\nfn second() -> Int {\n    20\n}\n";
    let sides = Sides::new("clean-fallback", base, ours, theirs);

    let output = sides.run();

    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    // A resolved file is a success whatever route resolved it. This used to
    // say it had declined, on a file with nothing left to resolve.
    assert!(
        output.stderr.is_empty(),
        "a clean merge said something was wrong: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let merged = sides.ours_now();
    assert!(merged.contains("    10"), "{merged}");
    assert!(merged.contains("    20"), "{merged}");
    assert!(
        std::fs::read_dir(&sides.dir)
            .expect("merge directory")
            .all(|entry| {
                !entry
                    .expect("entry")
                    .file_name()
                    .to_string_lossy()
                    .starts_with(".wzi-output-")
            })
    );
}

#[test]
fn a_missing_git_fallback_still_publishes_both_sides() {
    let sides = Sides::new(
        "no-git",
        PURE,
        "fn work(n: Int) -> Int {\n    n + 100\n}\n",
        "fn work(n: Int) -> Int {\n    n - 7\n}\n",
    );
    let output = wzi_without_git(&[
        "merge",
        &sides.base.display().to_string(),
        &sides.ours.display().to_string(),
        &sides.theirs.display().to_string(),
    ]);

    assert!(!output.status.success());
    let merged = sides.ours_now();
    assert!(merged.contains("100"), "{merged}");
    assert!(merged.contains("- 7"), "{merged}");
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("unavailable"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// A side the lexer cannot read is a conflict, not a crash — and the file is
/// still left with both sides in it.
#[test]
fn a_side_that_does_not_lex_is_a_conflict() {
    let sides = Sides::new(
        "unlexable",
        PURE,
        "fn work(n: Int) -> Int {\n    \"unterminated\n}\n",
        "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
    );
    let output = sides.run();
    assert!(!output.status.success());
    assert!(!sides.ours_now().is_empty(), "it wrote nothing");
}

#[test]
fn a_read_only_merge_target_is_never_replaced() {
    let sides = Sides::new(
        "read-only-target",
        PURE,
        "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n",
    );
    let before = sides.ours_now();
    let permissions = std::fs::metadata(&sides.ours)
        .expect("metadata")
        .permissions();
    let mut read_only = permissions.clone();
    read_only.set_readonly(true);
    std::fs::set_permissions(&sides.ours, read_only).expect("read-only target");

    let output = sides.run();

    std::fs::set_permissions(&sides.ours, permissions).expect("writable cleanup");
    assert!(!output.status.success());
    assert_eq!(sides.ours_now(), before);
    assert!(
        String::from_utf8_lossy(&output.stderr).contains("read-only"),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
}

#[cfg(unix)]
#[test]
fn an_explicit_merge_output_link_is_never_followed() {
    use std::os::unix::fs::symlink;

    let sides = Sides::new(
        "output-link",
        PURE,
        "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n",
    );
    let target = sides.dir.join("precious.wzi");
    let linked = sides.dir.join("result.wzi");
    std::fs::write(&target, "keep me").expect("target");
    symlink(&target, &linked).expect("result link");
    let output = wzi(&[
        "merge",
        &sides.base.display().to_string(),
        &sides.ours.display().to_string(),
        &sides.theirs.display().to_string(),
        &linked.display().to_string(),
    ]);

    assert!(!output.status.success());
    assert_eq!(std::fs::read_to_string(&target).expect("target"), "keep me");
    assert!(
        std::fs::symlink_metadata(&linked)
            .expect("result link")
            .file_type()
            .is_symlink()
    );
}

/// `%A` is where git expects the answer, and a fourth argument overrides it.
#[test]
fn the_result_goes_where_it_was_asked_to_go() {
    let sides = Sides::new(
        "outpath",
        PURE,
        "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n",
        "fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n",
    );
    let elsewhere = sides.dir.join("result.wzi");
    let output = wzi(&[
        "merge",
        &sides.base.display().to_string(),
        &sides.ours.display().to_string(),
        &sides.theirs.display().to_string(),
        &elsewhere.display().to_string(),
    ]);
    assert!(output.status.success(), "{output:?}");
    assert!(
        std::fs::read_to_string(&elsewhere)
            .expect("the named file")
            .contains("uses fs.read, io")
    );
    // And `ours` was left exactly as it was.
    assert!(
        !sides.ours_now().contains("fs.read, io"),
        "it wrote over `ours` as well"
    );
}

/// A path that is not there is a message and an exit status, not a panic —
/// during a merge, of all times.
#[test]
fn a_missing_side_is_reported() {
    let output = wzi(&["merge", "no-base.wzi", "no-ours.wzi", "no-theirs.wzi"]);
    assert_eq!(output.status.code(), Some(1));
    let said = String::from_utf8_lossy(&output.stderr);
    assert!(said.starts_with("error: "), "{said}");
    assert!(said.contains("no-base.wzi"), "it did not say which: {said}");
}

/// The driver is idempotent: merging its own output with either side again
/// changes nothing. A merge driver that is not is one that fights the next
/// merge.
#[test]
fn merging_the_result_again_changes_nothing() {
    let ours = "fn work(n: Int) -> Int uses io {\n    n + 1\n}\n";
    let theirs = "fn work(n: Int) -> Int uses fs.read {\n    n + 1\n}\n";
    let sides = Sides::new("idempotent", PURE, ours, theirs);
    assert!(sides.run().status.success());
    let once = sides.ours_now();

    let again = Sides::new("idempotent-2", PURE, &once, theirs);
    assert!(
        again.run().status.success(),
        "the result would not re-merge"
    );
    assert_eq!(again.ours_now(), once, "a second merge moved it");
}
