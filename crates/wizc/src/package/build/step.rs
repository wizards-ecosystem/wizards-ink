use std::path::Path;

use crate::api::Session;
use crate::compiler_control::{CompilerError, CompilerRequest};
use crate::diagnostics::Severity;
use wizhost::plugin::{self, Invocation};
use wizhost::trees::Files;

use super::super::refuse;
use super::super::store::{Project, meter};
use super::{BuildStep, PluginDecl};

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
    let invocation = Invocation {
        step: step.name.clone(),
        plugin: step.plugin.clone(),
        environment: decl.environment.clone(),
        tools: decl.tools.clone(),
        network: decl.network,
        outputs: step.outputs.clone(),
    };
    plugin::run(
        &meter(request),
        (&project.dir, &project.root),
        &invocation,
        &program,
        inputs,
    )
}
