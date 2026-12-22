//! A build plugin's run: the tools it pins, the stage it sees and the outputs it leaves.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};

use cap_std::fs::Dir;
use wizexec::authority::{Allowance, Launch};
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::ProductionDriver;
use wizexec::sha256::sha256_hex;
use wizir::code::Program;
use wizir::ids::MainAbi;

use crate::Refusal;
use crate::trees::{self, Files};

/// One build step and what its plugin declares.
#[derive(Debug)]
pub struct Invocation {
    pub step: String,
    pub plugin: String,
    pub environment: Vec<String>,
    pub tools: Vec<String>,
    pub network: bool,
    pub outputs: Vec<String>,
}

impl Invocation {
    /// The `--allow` grants the declaration implies; every file grant is bound to the staging directory.
    fn grants(&self) -> Vec<String> {
        let mut grants = vec!["fs.read:.".to_string(), "fs.write:.".to_string()];
        if !self.environment.is_empty() {
            grants.push(format!("env:{}", self.environment.join(",")));
        }
        grants.extend(self.tools.iter().map(|tool| format!("process:{tool}")));
        if self.network {
            grants.push("net".to_string());
        }
        grants
    }
}

/// The sha256 of each declared tool as `process.spawn` resolves it now, as `name:sha256`, sorted.
pub fn tool_digests<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    names: &[String],
) -> Result<Vec<String>, E> {
    const MAX_TOOL_BYTES: u64 = 256 << 20;
    let mut pinned = Vec::with_capacity(names.len());
    for name in names {
        work(0)?;
        let found = wizexec::runtime::host::resolve_executable(name, None).map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                Refusal::new(
                    "tool-not-found",
                    name,
                    format_args!(
                        "the plugin declares the tool `{name}` and no `PATH` directory holds it"
                    ),
                )
            } else {
                Refusal::new(
                    "tool-not-found",
                    name,
                    format_args!(
                        "the plugin declares the tool `{name}`, which cannot run: {}",
                        wizexec::io::io_reason(&error)
                    ),
                )
            }
        })?;
        let mut content = Vec::new();
        std::fs::File::open(&found)
            .and_then(|file| file.take(MAX_TOOL_BYTES + 1).read_to_end(&mut content))
            .map_err(|error| trees::unreadable(&found, &error))?;
        if content.len() as u64 > MAX_TOOL_BYTES {
            return Err(Refusal::new(
                "tool-too-large",
                name,
                format_args!(
                    "the tool `{name}` is larger than the {MAX_TOOL_BYTES} bytes a build pins"
                ),
            )
            .into());
        }
        work(content.len() as u64 / 64 + 1)?;
        pinned.push(format!("{name}:{}", sha256_hex(&content)));
    }
    pinned.sort();
    Ok(pinned)
}

const STAGES: &str = ".wzi/stage";

/// A fresh directory for one run; dropping it, however the run ended, removes it.
struct Stage {
    parent: Dir,
    name: String,
    path: PathBuf,
}

impl Stage {
    fn create(project: &Dir, root: &Path) -> Result<Self, Refusal> {
        project
            .create_dir_all(STAGES)
            .map_err(|error| trees::cannot_write(STAGES, &error))?;
        let parent = project
            .open_dir(STAGES)
            .map_err(|error| trees::cannot_write(STAGES, &error))?;
        let name = trees::unique("step");
        parent
            .create_dir(&name)
            .map_err(|error| trees::cannot_write(STAGES, &error))?;
        let path = std::path::absolute(root.join(STAGES).join(&name))
            .map_err(|error| trees::cannot_write(STAGES, &error))?;
        Ok(Self { parent, name, path })
    }

    fn dir(&self) -> Result<Dir, Refusal> {
        self.parent
            .open_dir(&self.name)
            .map_err(|error| trees::unreadable(&self.path, &error))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.parent.remove_dir_all(&self.name);
    }
}

fn launch_refused(invocation: &Invocation, what: &str, why: &str) -> Refusal {
    Refusal::new(
        "undeclared-effect",
        &invocation.step,
        format_args!(
            "the plugin of step `{}` {what}: {why}\n  path scope is enforced per path: the plugin sees its declared inputs and the staging directory, nothing else",
            invocation.step
        ),
    )
}

/// Runs the plugin once on the VM in a fresh stage under the project `dir`, which lies at `root`, and returns the files it wrote, which are exactly the step's outputs.
pub fn run<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    (dir, root): (&Dir, &Path),
    invocation: &Invocation,
    program: &Program,
    inputs: &[(String, Vec<u8>)],
) -> Result<Files, E> {
    if !program
        .main
        .is_some_and(|entry| entry.abi == MainAbi::RootCaps)
    {
        return Err(Refusal::new(
            "invalid-plugin",
            &invocation.step,
            format_args!(
                "the plugin of step `{}` has no `fn main(caps: Caps)`",
                invocation.step
            ),
        )
        .into());
    }
    let stage = Stage::create(dir, root)?;
    let dir = stage.dir()?;
    trees::write_files(work, &dir, STAGES, inputs)?;
    for parent in invocation
        .outputs
        .iter()
        .filter_map(|output| output.rsplit_once('/'))
    {
        dir.create_dir_all(parent.0)
            .map_err(|error| trees::cannot_write(STAGES, &error))?;
    }
    drop(dir);
    let allowance = Allowance::parse(&invocation.grants(), false).map_err(|error| {
        launch_refused(
            invocation,
            "declares more than this toolchain provides",
            &error.to_string(),
        )
    })?;
    let launch = Launch::derive(program, &allowance).map_err(|refusal| {
        launch_refused(
            invocation,
            "exercises more than its `[plugin]` declares",
            &refusal.withheld.explain("the plugin", "uses"),
        )
    })?;
    let (mut out, mut err) = (std::io::sink(), std::io::sink());
    let outcome = {
        let mut driver =
            ProductionDriver::new(vec![invocation.plugin.clone()], 0, &mut out, &mut err)
                .below(stage.path.clone());
        wizvm::run_compiled_main(program, &launch, &mut driver, ExecutionProfile::default())
    };
    if let Some(text) = outcome
        .entry_error
        .or(outcome.failure)
        .or((outcome.code != 0).then(|| format!("exit code {}", outcome.code)))
    {
        return Err(Refusal::new(
            "plugin-failed",
            &invocation.step,
            format_args!(
                "the plugin of step `{}` did not finish, so its stage is discarded: {}",
                invocation.step,
                text.trim_end()
            ),
        )
        .into());
    }
    work(0)?;
    outputs(work, &stage, invocation, inputs)
}

fn outputs<E: From<Refusal>>(
    work: &impl Fn(u64) -> Result<(), E>,
    stage: &Stage,
    invocation: &Invocation,
    inputs: &[(String, Vec<u8>)],
) -> Result<Files, E> {
    let given: HashMap<&str, &[u8]> = inputs
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()))
        .collect();
    let mut written = Files::new();
    for (path, content) in trees::read_all(work, &stage.dir()?, STAGES)? {
        if given.get(path.as_str()) == Some(&content.as_slice()) {
            continue;
        }
        if !invocation.outputs.contains(&path) {
            return Err(Refusal::new(
                "undeclared-output",
                &invocation.step,
                format_args!(
                    "step `{}` wrote `{path}`, which its `outputs` do not declare; the stage is discarded",
                    invocation.step
                ),
            ).into());
        }
        written.push((path, content));
    }
    if let Some(missing) = invocation
        .outputs
        .iter()
        .find(|output| !written.iter().any(|(path, _)| path == *output))
    {
        return Err(Refusal::new(
            "missing-output",
            &invocation.step,
            format_args!(
                "step `{}` declares the output `{missing}` and the plugin did not write it",
                invocation.step
            ),
        )
        .into());
    }
    Ok(written)
}
