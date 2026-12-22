#![allow(
    dead_code,
    reason = "each test binary that includes this module uses a different part of it"
)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

/// The `wzi` under test: this build's, or the one in the staged toolchain `WIZZY_FRONTEND` names.
pub(super) fn executable() -> PathBuf {
    std::env::var_os("WIZZY_FRONTEND").map_or_else(
        || env!("CARGO_BIN_EXE_wzi").into(),
        |toolchain| {
            Path::new(&toolchain)
                .join("bin")
                .join(format!("wzi{}", std::env::consts::EXE_SUFFIX))
        },
    )
}

pub(super) fn wzi(dir: &Path, args: &[&str]) -> Output {
    Command::new(executable())
        .current_dir(dir)
        .args(args)
        .output()
        .expect("the toolchain runs")
}

pub(super) fn text(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).to_string();
    text.push_str(&String::from_utf8_lossy(&output.stderr));
    text
}

pub(super) fn copy_tree(from: &Path, to: &Path) {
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
