use std::collections::HashSet;
use std::io::{BufRead as _, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use cap_std::ambient_authority;
use cap_std::fs::Dir;
use serde::{Deserialize, Serialize};
use wizexec::foreign::native::libraries::host_triple;
use wizexec::package::{MAX_LIST, is_digest, is_tool, is_variable, path_problem};
use wizhost::plugin::{self, Invocation};
use wizhost::trees::unreadable_package;
use wizhost::unmetered;

use super::Image;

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

impl From<wizhost::Refusal> for Refusal {
    fn from(refusal: wizhost::Refusal) -> Self {
        Self::new(refusal.code, &refusal.path, refusal.message)
    }
}

fn refused(code: &'static str, path: &str, why: &str) -> Refusal {
    wizhost::Refusal::new(code, path, format_args!("{why}")).into()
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
    finish(digests(names).map(|tools| Tools {
        triple: host_triple(),
        tools,
    }))
}

fn digests(names: &[String]) -> Result<Vec<String>, Refusal> {
    if names.len() > MAX_LIST * MAX_LIST {
        return Err(refused(
            "invalid-tool",
            "tools",
            "the build names too many tools",
        ));
    }
    if let Some(name) = names.iter().find(|name| !is_tool(name)) {
        return Err(refused(
            "invalid-tool",
            name,
            "write a bare executable name",
        ));
    }
    Ok(plugin::tool_digests(&unmetered, names)?)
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
    if image == Path::new("-") || !is_digest(sha256) {
        return Err(Refusal::new(
            "invalid-image",
            "image",
            "the staged image needs a path and SHA-256 digest",
        ));
    }
    let program = Image {
        path: PathBuf::from(image),
        project: None,
        launch_bytes: None,
        sha256: Some(sha256.to_string()),
    }
    .read(0)
    .map_err(|error| Refusal::new(error.code(), "image", error.to_string()))?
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
    let invocation = Invocation {
        step: header.step,
        plugin: header.plugin,
        environment: header.environment,
        tools: header.tools,
        network: header.network,
        outputs: header.outputs,
    };
    check(&invocation, &files)?;
    let root = Path::new(".");
    let dir = Dir::open_ambient_dir(root, ambient_authority())
        .map_err(|error| unreadable_package(root, &error))?;
    Ok(plugin::run(
        &unmetered,
        (&dir, root),
        &invocation,
        &program,
        &files,
    )?)
}

fn check(invocation: &Invocation, inputs: &[(String, Vec<u8>)]) -> Result<(), Refusal> {
    if invocation.tools.len() > MAX_LIST
        || invocation.environment.len() > MAX_LIST
        || !invocation.tools.iter().all(|name| is_tool(name))
        || !invocation.environment.iter().all(|name| is_variable(name))
        || invocation.outputs.is_empty()
        || invocation.outputs.len() > MAX_LIST
    {
        return Err(refused(
            "invalid-plugin-request",
            &invocation.step,
            "invalid output list, tool or environment declaration",
        ));
    }
    let mut seen = HashSet::new();
    for (path, _) in inputs {
        if let Some(why) = path_problem(path, false) {
            return Err(refused("invalid-input", path, &why));
        }
        if !seen.insert(path) {
            return Err(refused("invalid-input", path, "the input appears twice"));
        }
    }
    let mut outputs = HashSet::new();
    for output in &invocation.outputs {
        if let Some(why) = path_problem(output, false) {
            return Err(refused("invalid-output", output, &why));
        }
        if !outputs.insert(output) {
            return Err(refused(
                "duplicate-output",
                output,
                "the output appears twice",
            ));
        }
    }
    Ok(())
}
