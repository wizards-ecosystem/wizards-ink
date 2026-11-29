use std::process::Command;

use wizrt::{Body, Builtin, Callee, Image, Instruction as I, ValueType as T};

fn artifact(name: &str) -> (std::path::PathBuf, Vec<u8>) {
    printing(name, "detached")
}

fn printing(name: &str, text: &str) -> (std::path::PathBuf, Vec<u8>) {
    let image = Image::new(
        0,
        vec![text.to_string()],
        vec![
            Body::new(
                vec![],
                T::Unit,
                2,
                vec![
                    I::String { dst: 0, string: 0 },
                    I::Call {
                        dst: 1,
                        callee: Callee::Builtin(Builtin::Print),
                        arguments: 0,
                        count: 1,
                    },
                    I::Return { src: 1 },
                ],
            )
            .unwrap(),
        ],
    )
    .unwrap();
    let bytes = wizrt::encode(&image).unwrap();
    let path = std::env::temp_dir().join(format!("wizrun-{}-{name}.wzb", std::process::id()));
    let _ = std::fs::remove_file(&path);
    (path, bytes)
}

#[test]
fn the_runner_executes_an_artifact_without_the_compiler() {
    let (path, bytes) = artifact("valid");
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_wizrun"))
        .arg(&path)
        .output()
        .unwrap();
    assert!(output.status.success());
    assert_eq!(output.stdout, b"detached\n");
    assert!(output.stderr.is_empty());
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_runner_reports_the_exact_unsupported_version_contract() {
    let (path, mut bytes) = artifact("unsupported-version");
    bytes[8] = 2;
    std::fs::write(&path, bytes).unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_wizrun"))
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert_eq!(output.stderr, b"error: artifact version is unsupported\n");
    std::fs::remove_file(path).unwrap();
}

#[test]
fn the_runner_rejects_an_oversized_sparse_file_before_reading_its_contents() {
    let (path, _) = artifact("oversized");
    let file = std::fs::File::create(&path).unwrap();
    file.set_len(wizrt::MAX_ARTIFACT_BYTES as u64 + 1).unwrap();
    drop(file);

    let output = Command::new(env!("CARGO_BIN_EXE_wizrun"))
        .arg(&path)
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(output.stdout.is_empty());
    assert!(String::from_utf8_lossy(&output.stderr).contains(&format!(
        "artifact exceeds the {}-byte limit",
        wizrt::MAX_ARTIFACT_BYTES
    )));
    std::fs::remove_file(path).unwrap();
}

#[test]
fn a_reader_that_stops_reading_ends_the_runner_quietly() {
    let (path, bytes) = printing("closed-pipe", &"wizzy ".repeat(40_000));
    std::fs::write(&path, bytes).unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_wizrun"))
        .arg(&path)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    let ended = child.wait_with_output().unwrap();
    assert_eq!(ended.status.code(), Some(141));
    assert!(
        ended.stderr.is_empty(),
        "{}",
        String::from_utf8_lossy(&ended.stderr)
    );
    std::fs::remove_file(path).unwrap();
}
