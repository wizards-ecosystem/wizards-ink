use std::collections::HashMap;
use std::path::{Path, PathBuf};

use cap_std::fs::Dir;

use crate::api::Session;
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Severity;
use wizexec::authority::{Allowance, Launch};
use wizexec::execution::ExecutionProfile;
use wizexec::runtime::ProductionDriver;
use wizir::ids::MainAbi;

use super::super::refuse;
use super::super::store::{self, Files, Project};
use super::{BuildStep, PLUGIN_ENTRY, PluginDecl};

const STAGES: &str = ".wzi/stage";

/// A fresh directory for one run; dropping it, however the run ended, removes it.
struct Stage {
    parent: Dir,
    name: String,
    path: PathBuf,
}

impl Stage {
    fn create(project: &Project) -> Result<Self, CompilerError> {
        project
            .dir
            .create_dir_all(STAGES)
            .map_err(|error| store::cannot_write(STAGES, &error))?;
        let parent = project
            .dir
            .open_dir(STAGES)
            .map_err(|error| store::cannot_write(STAGES, &error))?;
        let name = store::unique("step");
        parent
            .create_dir(&name)
            .map_err(|error| store::cannot_write(STAGES, &error))?;
        let path = std::path::absolute(project.root.join(STAGES).join(&name))
            .map_err(|error| store::cannot_write(STAGES, &error))?;
        Ok(Self { parent, name, path })
    }

    fn dir(&self) -> Result<Dir, CompilerError> {
        self.parent
            .open_dir(&self.name)
            .map_err(|error| store::unreadable(&self.path, &error))
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        let _ = self.parent.remove_dir_all(&self.name);
    }
}

fn launch_refused(step: &BuildStep, what: &str, why: &str) -> CompilerError {
    refuse(
        "undeclared-effect",
        &step.name,
        None,
        format_args!(
            "the plugin of step `{}` {what}: {why}\n  path scope is enforced per path: the plugin sees its declared inputs and the staging directory, nothing else",
            step.name
        ),
    )
}

/// Runs the plugin once on the VM in a fresh stage and returns the files it wrote, which are exactly the step's outputs; `sources` are the plugin's `src/` files as its tree digest covered them, named under `root`.
pub(super) fn run(
    request: &CompilerRequest,
    project: &Project,
    step: &BuildStep,
    decl: &PluginDecl,
    root: &Path,
    sources: &[(String, String)],
    inputs: &[(String, Vec<u8>)],
) -> Result<Files, CompilerError> {
    let session = Session::open_project_hashed_with_request(request, root, sources, None)?;
    if let Some(error) = session
        .diagnostics_with_request(request)?
        .iter()
        .find(|entry| entry.diagnostic.severity == Severity::Error)
    {
        return Err(refuse(
            "invalid-plugin",
            &error.file,
            None,
            format_args!(
                "the plugin of step `{}` does not check: {}",
                step.name, error.diagnostic.message
            ),
        ));
    }
    let checked = &session.checked;
    let units: Vec<_> = session.modules.iter().map(|module| module.unit()).collect();
    let program = crate::vm::compile(checked, &units).map_err(|error| {
        refuse(
            "plugin-failed",
            &step.name,
            None,
            format_args!(
                "the plugin of step `{}` does not compile: {error}",
                step.name
            ),
        )
    })?;
    run_image(request, project, step, decl, &program, inputs)
}

pub(super) fn run_image(
    request: &CompilerRequest,
    project: &Project,
    step: &BuildStep,
    decl: &PluginDecl,
    program: &wizir::code::Program,
    inputs: &[(String, Vec<u8>)],
) -> Result<Files, CompilerError> {
    if !program
        .main
        .is_some_and(|entry| entry.abi == MainAbi::RootCaps)
    {
        return Err(refuse(
            "invalid-plugin",
            &step.name,
            None,
            format_args!(
                "the plugin of step `{}` has no `fn {PLUGIN_ENTRY}(caps: Caps)`",
                step.name
            ),
        ));
    }
    let stage = Stage::create(project)?;
    let dir = stage.dir()?;
    store::write_files(request, &dir, STAGES, inputs)?;
    for parent in step
        .outputs
        .iter()
        .filter_map(|output| output.rsplit_once('/'))
    {
        dir.create_dir_all(parent.0)
            .map_err(|error| store::cannot_write(STAGES, &error))?;
    }
    drop(dir);
    let allowance = Allowance::parse(&decl.grants(), false).map_err(|error| {
        launch_refused(
            step,
            "declares more than this toolchain provides",
            &error.to_string(),
        )
    })?;
    let launch = Launch::derive(program, &allowance).map_err(|refusal| {
        launch_refused(
            step,
            "exercises more than its `[plugin]` declares",
            &refusal.withheld.explain("the plugin", "uses"),
        )
    })?;
    let (mut out, mut err) = (std::io::sink(), std::io::sink());
    let outcome = {
        let mut driver = ProductionDriver::new(vec![step.plugin.clone()], 0, &mut out, &mut err)
            .below(stage.path.clone());
        crate::vm::run_compiled_main(program, &launch, &mut driver, ExecutionProfile::default())
    };
    if let Some(text) = outcome
        .entry_error
        .or(outcome.failure)
        .or((outcome.code != 0).then(|| format!("exit code {}", outcome.code)))
    {
        return Err(refuse(
            "plugin-failed",
            &step.name,
            None,
            format_args!(
                "the plugin of step `{}` did not finish, so its stage is discarded: {}",
                step.name,
                text.trim_end()
            ),
        ));
    }
    request.poll()?;
    outputs(request, &stage, step, inputs)
}

fn outputs(
    request: &CompilerRequest,
    stage: &Stage,
    step: &BuildStep,
    inputs: &[(String, Vec<u8>)],
) -> Result<Files, CompilerError> {
    let given: HashMap<&str, &[u8]> = inputs
        .iter()
        .map(|(path, content)| (path.as_str(), content.as_slice()))
        .collect();
    let mut written = Files::new();
    for (path, content) in store::read_all(request, &stage.dir()?, STAGES)? {
        if given.get(path.as_str()) == Some(&content.as_slice()) {
            continue;
        }
        if !step.outputs.contains(&path) {
            return Err(refuse(
                "undeclared-output",
                &step.name,
                None,
                format_args!(
                    "step `{}` wrote `{path}`, which its `outputs` do not declare; the stage is discarded",
                    step.name
                ),
            ));
        }
        written.push((path, content));
    }
    if let Some(missing) = step
        .outputs
        .iter()
        .find(|output| !written.iter().any(|(path, _)| path == *output))
    {
        return Err(refuse(
            "missing-output",
            &step.name,
            None,
            format_args!(
                "step `{}` declares the output `{missing}` and the plugin did not write it",
                step.name
            ),
        ));
    }
    Ok(written)
}
