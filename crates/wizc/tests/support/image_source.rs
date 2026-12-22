//! Where a gate's images come from: stage 0 in process or, when `WIZZY_FRONTEND` names a toolchain staged
//! with `--frontend wizzy`, the compiler installed there.
#![allow(
    dead_code,
    reason = "each crate that includes this module uses a different part of it"
)]

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

use wizir::code::Program;

/// The image of one source read as `file`; `None` when stage 0 is the compiler under test.
pub(crate) fn of_source(file: &str, source: &str) -> Option<Result<Vec<u8>, String>> {
    emitted(["image".as_ref(), file.as_ref()], source)
}

pub(crate) fn of_project(root: &Path) -> Option<Result<Vec<u8>, String>> {
    emitted(["project-image".as_ref(), root.as_os_str()], "")
}

/// What `wzi check` reports for the project at `root`; `None` when stage 0 is the compiler under test.
pub(crate) fn check(root: &Path) -> Option<Output> {
    let compiler = compiler()?;
    let checked = Command::new(&compiler)
        .current_dir(root)
        .arg("check")
        .output();
    Some(checked.unwrap_or_else(|error| panic!("cannot run {}: {error}", compiler.display())))
}

/// The program `image` holds once verified, or stage 0's when it is the compiler under test.
pub(crate) fn program<E: Display>(
    image: Option<Result<Vec<u8>, String>>,
    stage_0: impl FnOnce() -> Result<Program, E>,
) -> Result<Program, String> {
    match image {
        Some(image) => wizir::image::decode(&image?).map_err(|error| error.to_string()),
        None => stage_0().map_err(|error| error.to_string()),
    }
}

fn compiler() -> Option<PathBuf> {
    let toolchain = std::env::var_os("WIZZY_FRONTEND")?;
    let name = format!("wzi{}", std::env::consts::EXE_SUFFIX);
    Some(Path::new(&toolchain).join("bin").join(name))
}

fn emitted(args: [&OsStr; 2], source: &str) -> Option<Result<Vec<u8>, String>> {
    let compiler = compiler()?;
    Some(match run(&compiler, args, source) {
        Ok(output) if output.status.success() && output.stderr.is_empty() => Ok(output.stdout),
        Ok(output) => Err(format!(
            "{} exited with {}: {}",
            compiler.display(),
            output.status,
            String::from_utf8_lossy(&output.stderr)
        )),
        Err(error) => Err(format!("cannot run {}: {error}", compiler.display())),
    })
}

fn run(compiler: &Path, args: [&OsStr; 2], source: &str) -> std::io::Result<Output> {
    let mut child = Command::new(compiler)
        .env_clear()
        // A locked build step's tools are found on it.
        .envs(std::env::var_os("PATH").map(|path| ("PATH", path)))
        .arg("internal")
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    // The compiler reads its input to the end before it writes.
    let sent = child
        .stdin
        .take()
        .expect("piped input")
        .write_all(source.as_bytes());
    let output = child.wait_with_output()?;
    if output.status.success() {
        sent?;
    }
    Ok(output)
}
