//! The crucible driven by the commands a person types: the lock hands `wzi run` and `wzi test` the built libraries and the shipped plugin.
#![cfg(target_os = "linux")]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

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

fn copy(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap().flatten() {
        let target = to.join(entry.file_name());
        if entry.path().is_dir() {
            copy(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_wzi"))
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

fn built() -> World {
    let scratch = std::env::temp_dir().join(format!("wzi-interop-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    let base = scratch.join("evals/package-interop");
    let app = base.join("notes");
    copy(&Path::new(INTEROP).join("notes"), &app);
    copy(&Path::new(INTEROP).join("registry"), &base.join("registry"));
    copy(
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
    copy(&Path::new(NATIVE).join("zstd"), &app.join("native/zstd"));
    let trusted = wzi(&app, &["audit", "--trust"]);
    assert!(trusted.status.success(), "{}", text(&trusted));
    World { scratch, app }
}

fn key(text: &str) -> String {
    wizc::sha256::sha256_hex(text.as_bytes())
}

#[test]
fn run_and_test_load_the_locked_libraries_and_the_locked_plugin() {
    let world = built();
    let database = world.app.join("notes.db");
    let alpha = key("alpha");
    let ran = wzi(
        &world.app,
        &[
            "run",
            "--allow",
            "io",
            "--allow",
            "env",
            "--allow",
            "fs",
            "--allow",
            "ambient",
            "--",
            database.to_str().unwrap(),
            "out",
            "put:alpha",
            &format!("get:{alpha}"),
            "put:a\u{c}b",
            "put:after",
        ],
    );
    let shown = text(&ran);
    assert!(ran.status.success(), "{shown}");
    let answers: Vec<&str> = shown
        .lines()
        .filter(|line| !line.starts_with("formatter:"))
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
}
