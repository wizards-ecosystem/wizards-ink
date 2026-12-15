use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde::{Deserialize, Serialize};
use wizc::compiler_control::{CompilerError, CompilerProfile, CompilerRequest};
use wizc::package::{self, BuildStep, Determinism, PluginDecl};
use wizexec::foreign::native::libraries::host_triple;

use super::{Failure, Image};

const MAX_HEADER_BYTES: u64 = 16 << 20;
const MAX_STAGE_BYTES: u64 = 64 << 20;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Input {
    path: String,
    length: u64,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Header {
    step: String,
    plugin: String,
    environment: Vec<String>,
    tools: Vec<String>,
    network: bool,
    outputs: Vec<String>,
    inputs: Vec<Input>,
}

#[derive(Serialize)]
struct File {
    path: String,
    length: usize,
}

#[derive(Serialize)]
struct Files {
    triple: String,
    files: Vec<File>,
}

#[derive(Serialize)]
struct Tools {
    triple: String,
    tools: Vec<String>,
}

#[derive(Serialize)]
struct Refusal {
    code: String,
    path: String,
    message: String,
}

impl Refusal {
    fn new(code: &str, path: &str, message: impl Into<String>) -> Self {
        Self {
            code: code.to_string(),
            path: path.to_string(),
            message: message.into(),
        }
    }
}

impl From<CompilerError> for Refusal {
    fn from(error: CompilerError) -> Self {
        let path = match &error {
            CompilerError::Load(load) => load.path.as_str(),
            _ => ".",
        };
        Self::new(error.code(), path, error.to_string())
    }
}

fn image_error(error: &Failure) -> Refusal {
    let code = error.code();
    Refusal::new(
        code,
        "image",
        super::super::FailureMessage(error).to_string(),
    )
}

fn answer<T: Serialize>(value: &T) -> std::io::Result<()> {
    let mut output = std::io::stdout().lock();
    serde_json::to_writer(&mut output, value).map_err(std::io::Error::other)?;
    output.write_all(b"\n")?;
    output.flush()
}

fn finish<T: Serialize>(result: Result<T, Refusal>) -> ExitCode {
    let written = match result {
        Ok(value) => answer(&value),
        Err(error) => answer(&serde_json::json!({ "error": error })),
    };
    if written.is_ok() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

pub(super) fn tools(names: &[String]) -> ExitCode {
    let request = CompilerRequest::new(CompilerProfile::default());
    finish(
        package::executable_digests(&request, names)
            .map(|tools| Tools {
                triple: host_triple(),
                tools,
            })
            .map_err(Refusal::from),
    )
}

pub(super) fn run(image: &Path, sha256: &str) -> ExitCode {
    let result = prepare(image, sha256);
    match result {
        Ok(files) => {
            let header = Files {
                triple: host_triple(),
                files: files
                    .iter()
                    .map(|(path, content)| File {
                        path: path.clone(),
                        length: content.len(),
                    })
                    .collect(),
            };
            let mut output = std::io::stdout().lock();
            let written = serde_json::to_writer(&mut output, &header)
                .map_err(std::io::Error::other)
                .and_then(|()| output.write_all(b"\n"))
                .and_then(|()| {
                    for (_, content) in files {
                        output.write_all(&content)?;
                    }
                    output.flush()
                });
            if written.is_ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        Err(error) => finish::<Files>(Err(error)),
    }
}

fn prepare(image: &Path, sha256: &str) -> Result<Vec<(String, Vec<u8>)>, Refusal> {
    if image == Path::new("-") || !package::is_digest(sha256) {
        return Err(Refusal::new(
            "invalid-image",
            "image",
            "the staged image needs a path and SHA-256 digest",
        ));
    }
    let program = Image {
        path: PathBuf::from(image),
        project: None,
        sha256: Some(sha256.to_string()),
    }
    .read(0)
    .map_err(|error| image_error(&error))?
    .program;
    let mut input = std::io::stdin().lock();
    let mut line = Vec::new();
    (&mut input)
        .take(MAX_HEADER_BYTES + 1)
        .read_until(b'\n', &mut line)
        .map_err(|error| Refusal::new("invalid-plugin-request", ".", error.to_string()))?;
    if line.len() as u64 > MAX_HEADER_BYTES || line.last() != Some(&b'\n') {
        return Err(Refusal::new(
            "invalid-plugin-request",
            ".",
            "the plugin request has no bounded header",
        ));
    }
    let header: Header = serde_json::from_slice(&line)
        .map_err(|error| Refusal::new("invalid-plugin-request", ".", error.to_string()))?;
    if header.step.is_empty()
        || header.step.len() > 64
        || header.plugin.is_empty()
        || header.plugin.len() > 64
    {
        return Err(Refusal::new(
            "invalid-plugin-request",
            ".",
            "the step and plugin need bounded names",
        ));
    }
    if header.inputs.len() > 4096 || header.outputs.len() > 4096 {
        return Err(Refusal::new(
            "invalid-plugin-request",
            ".",
            "the plugin stage has too many files",
        ));
    }
    let mut remaining = MAX_STAGE_BYTES;
    let mut files = Vec::with_capacity(header.inputs.len());
    for entry in header.inputs {
        remaining = remaining.checked_sub(entry.length).ok_or_else(|| {
            Refusal::new(
                "invalid-input",
                &entry.path,
                "the input set exceeds the build stage limit",
            )
        })?;
        let size: usize = entry.length.try_into().map_err(|_| {
            Refusal::new(
                "invalid-input",
                &entry.path,
                "the input length is too large",
            )
        })?;
        let mut content = vec![0; size];
        input
            .read_exact(&mut content)
            .map_err(|error| Refusal::new("invalid-input", &entry.path, error.to_string()))?;
        files.push((entry.path, content));
    }
    if input
        .read(&mut [0; 1])
        .map_err(|error| Refusal::new("invalid-plugin-request", ".", error.to_string()))?
        != 0
    {
        return Err(Refusal::new(
            "invalid-plugin-request",
            ".",
            "extra bytes after the plugin inputs",
        ));
    }
    let request = CompilerRequest::new(CompilerProfile::default());
    let step = BuildStep {
        name: header.step,
        plugin: header.plugin,
        inputs: Vec::new(),
        outputs: header.outputs,
        libraries: Vec::new(),
    };
    let declaration = PluginDecl {
        environment: header.environment,
        tools: header.tools,
        network: header.network,
        native_compiler: false,
        determinism: Determinism::ToolDependent,
    };
    package::run_image_plugin(&request, &program, &step, &declaration, &files)
        .map_err(Refusal::from)
}
